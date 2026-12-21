# Read-only

The read grant on a project lets you view the graph and connect an agent to it, but not change the project state on the server.

| Allowed | Not allowed |
| --- | --- |
| See the project in the Zelk window | Open folders and connect GitLab |
| Search symbols, view relations | Reread the folder |
| View and compare versions | Make a version current, roll back, move a branch layer |
| View parse quality | Change build settings or download indexers |
| Issue an own MCP token and connect an agent | Delete projects, see the «База Zelk» (Zelk database) section |

An agent with your token reads the graph the same way as a developer's: MCP is read-only anyway.

Signing in and connecting the agent are described in the [Developer](developer.md) guide. Need more rights — ask the administrator.
