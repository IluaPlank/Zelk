# Getting started

From a bare machine to an agent that answers from your code graph. About 15–20 minutes plus indexing time.

```mermaid
flowchart LR
  Install["1. Install"] --> Status["2. Check"]
  Status --> Login["3. Admin login"]
  Login --> Folder["4. Project folder"]
  Folder --> Index["5. Indexing"]
  Index --> Users["6. Users"]
  Users --> Grant["7. Grants"]
  Grant --> Ide["8. IDE"]
  Ide --> Token["9. Token"]
  Token --> Check["10. Agent check"]
```

## 1. Install the server

Start Docker Desktop. Run `Zelk_mcp-setup.exe` and choose «Полная установка» (Full install). On the «Первый администратор» (First administrator) page set the login `admin` and a password. The rest can stay at defaults; at the end tick «Запускать сервер при входе в Windows» (Start the server at Windows sign-in).

In detail: [Server install](install-server.md).

## 2. Check that everything is running

```powershell
cd "$env:LOCALAPPDATA\Zelk"
.\Zelk-service.exe status
```

All four lines should say running or responding. If not: `.\Zelk-service.exe start`. If the administrator was not created: `.\Zelk-service.exe create-admin --login admin`.

## 3. Sign in to the Zelk window as administrator

Shortcut «Zelk» → login `admin` and the password from step 1.

## 4. Connect a project

«Открыть папку» (Open folder) → «Выбрать папку» (Choose folder) or «Открыть по пути» (Open by path) → a display name. For GitLab: «Подключить репозиторий GitLab» (Connect GitLab repository).

In detail: [Connect a project](admin.md#connect-a-project).

## 5. Wait for indexing

Progress is shown on the project card. For 1C the platform dictionary is picked up automatically if the platform is installed. The «Качество» (Quality) section shows how completely each language was parsed.

## 6. Create users

Shortcut «Настройки сервера» (Server settings) → sign in as `admin` → «Пользователи» (Users) → «Новый пользователь» (New user). If you work alone, skip steps 6 and 7: the administrator sees all projects.

## 7. Grant access

Server settings → «Пользователи» lists the connected projects. In «Право на проект» (Project grant) pick the login and project, role «разработчик» (developer) → «Выдать право» (Grant).

In detail: [Project grants](admin.md#project-grants).

## 8. Connect your IDE

Signed in with your own login in the Zelk window: «Настройки» → «Программы» (Programs) → tick Cursor, Codex or Claude Desktop.

## 9. Write the token into the project

Select the project on the left, then «Настройки» → «Записать токен в выбранный проект» (Write token to the selected project). The folder gets `.mcpgraph/token` (kept out of Git) and the agent rule `.cursor/rules/Zelk_mcp.mdc`. Restart the IDE and open that folder.

In detail: [Connect the agent](developer.md#connect-the-agent-to-an-ide).

## 10. Check the agent

Ask the agent:

> Call status from Zelk, then find the symbol SomeNameFromTheProject with workspace_symbols and show its brief.

The agent should return the graph version and a summary of the symbol: where it is declared, who calls it, what a change affects.

Did not work? See [Troubleshooting](troubleshooting.md).
