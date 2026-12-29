// Контракты HTTP API панели и команд Tauri. Типы описывают то, что отдают
// `crates/zelk-panel/src/main.rs` и `apps/desktop/src-tauri/src/main.rs`.

export type ApiError = { error: string };

export interface Project {
  id: string;
  name: string;
  slug: string;
  root: string;
  version_id: number | null;
  /** Источник GitLab без токена: токен лежит в хранилище секретов сервера. */
  gitlab?: { url: string; branch: string } | null;
}

export interface PythonInterpreter {
  path: string;
  label: string;
  default: boolean;
}

export interface ToolRow {
  name: string;
  language: string;
  version: string;
  executes_project_code: boolean;
  found: boolean;
  label: string;
  can_download: boolean;
}

/** Ответ `GET /api/projects/{id}/tools`: доверие к сборке, Python проекта и индексаторы SCIP. */
export interface ProjectTools {
  trust_build: boolean;
  python: {
    saved: string;
    selected: string;
    selected_runs: boolean;
    interpreters: PythonInterpreter[];
  };
  tools: ToolRow[];
}

/** Ответ `POST /api/gitlab/projects`. */
export interface GitlabConnected {
  id: string;
  name: string;
  commit: string;
  branch: string;
  started: boolean;
}

export interface ProjectToken {
  token: string;
  project_id: string;
  /** `null` — сервер слушает все адреса и своего внешнего имени не знает. */
  mcp_url: string | null;
  mcp_port: number;
  mcp_scheme: "http" | "https";
  stacks: string[];
}

export interface Job {
  phase: string;
  message?: string;
  error?: string;
  done?: number;
  total?: number;
  last_failure?: string;
}

export interface VersionRow {
  id: number;
  number: number;
  status: string;
  current: boolean;
  pinned: boolean;
  comment: string | null;
  symbols: number;
  edges: number;
}

export interface SymbolChange {
  change: string;
  kind: string;
  before: string | null;
  after: string | null;
  path: string | null;
}

export interface IdeStatus {
  cursor: boolean;
  codex: boolean;
  claude: boolean;
}

export type IdeName = keyof IdeStatus;

export interface AdminTable {
  name: string;
  title: string;
  kind: "service" | "graph";
  rows_estimate: number;
}

export interface AdminRows {
  table: string;
  kind: "service" | "graph";
  limit: number;
  offset: number;
  rows: Record<string, unknown>[];
}

/** Единственные изменения, которые принимает `POST /api/admin/pg/apply` (подтверждение добавляет окно). */
export type AdminOperation =
  | { op: "project_rename"; workspace: string; name: string }
  | { op: "token_revoke"; token_id: number }
  | { op: "user_upsert"; login: string; display_name: string }
  | { op: "grant_set"; workspace: string; login: string; role: "admin" | "developer" | "read_only" }
  | { op: "grant_remove"; workspace: string; login: string }
  | { op: "graph_verify"; version_id: number };

/** Команды окна Tauri: имя команды -> аргументы. */
export interface DesktopCommands {
  installed_server: Record<string, never>;
  ide_status: Record<string, never>;
  ide_set: { ide: IdeName; enabled: boolean };
  write_project_token: { server: string; token: string; projectId: string; mcpUrl: string | null; mcpPort: number; mcpScheme: string; stacks: string[] };
  local_root_get: { server: string; projectId: string };
  local_root_set: { server: string; projectId: string; root: string };
  panel_token_get: { server: string };
  panel_token_set: { server: string; token: string };
}

export function isApiError(body: unknown): body is ApiError {
  return typeof body === "object" && body !== null && "error" in body && typeof (body as ApiError).error === "string";
}

declare global {
  interface Window {
    __TAURI_INTERNALS__?: {
      invoke<K extends keyof DesktopCommands>(command: K, args?: DesktopCommands[K]): Promise<any>;
    };
  }
}
