# Client install

For a machine that needs only the Zelk window and the IDE bridge, while the server runs on another computer.

## What you need from the administrator

- The panel address, for example `https://zelk.company.local:8765`.
- Your login, password and grants on the projects you need.
- If the server has an internal certificate: the root certificate file (`.pem` or `.crt`).

The server must be installed in «Сервер для других компьютеров» (Server for other computers) mode with a TLS certificate. A server listening on `127.0.0.1` only cannot be reached from another machine.

## Install

1. Run `Zelk_mcp-setup.exe` and choose **«Только клиент»** (Client only).
2. On the **«Адрес панели»** (Panel address) page enter the server address.
3. The wizard installs only `zelk-desktop.exe` and writes the address into `client.json` next to it.

## Internal certificate

If the server certificate is not issued by a public certificate authority:

- **The Zelk window** trusts the Windows certificate store. Install the root certificate into "Trusted Root Certification Authorities" (double-click the file → "Install Certificate").
- **The IDE bridge** trusts public authorities plus a `ca.pem` file next to `zelk-desktop.exe` or the file named in the `ZELK_CA_FILE` environment variable. Copy the root certificate to `ca.pem` in the program folder.

## Sign in and connect the agent

The rest is as for the [Developer](developer.md): sign in, «Настройки» → «Программы» → tick Cursor, Codex or Claude Desktop.

## Token on another machine

The «Записать токен в выбранный проект» button writes the file into the project folder at the path **on the server**. If your working copy is at another path, create the file by hand:

1. Get a token: from the administrator («Пользователи» → «Токен MCP») or issue it on a machine where the path matches.
2. In the root of your working copy create `.mcpgraph/token`:

   ```text
   token=cg_your_token
   project_id=project id
   mcp_url=https://zelk.company.local:9020/mcp
   ```

3. Add `.mcpgraph/token` to `.gitignore`.

The bridge finds this file when the IDE opens the folder. If the server has no copy of your working tree, the bridge reads symbol text (`source`) and runs `search_text` against your local folder, checking file hashes against the graph.

## Connection check

In the Zelk window «Настройки» → «Для отладки» (For debugging): server address and the «Проверить связь» (Check connection) button. The «Сервер» (Server) section shows whether the server and its database respond.
