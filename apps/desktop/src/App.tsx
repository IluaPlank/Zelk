import { useEffect, useMemo, useRef, useState } from "react";
import type { IdeName, IdeStatus, Job, Project, ProjectToken, SymbolChange, VersionRow } from "./contracts";
import { isApiError } from "./contracts";
import { useAsk } from "./Ask";
import DatabasePanel from "./DatabasePanel";
import GitlabConnect from "./GitlabConnect";
import QualityTools from "./QualityTools";

const KIND = {
  "callable/function": "функция",
  "callable/method": "метод",
  "callable/procedure": "процедура",
  "type/class": "класс",
  "module/source_module": "модуль",
};

const LANGUAGE_STATUS = {
  complete: "разобран",
  partial: "частично",
  failed: "ошибка",
  unavailable: "не запускался",
  skipped: "пропущен",
};

const CHANGE = {
  ADDED: "добавлен",
  DELETED: "удалён",
  SIGNATURE_CHANGED: "изменилась подпись",
  RENAMED_OR_MOVED: "переименован",
  BODY_MODIFIED: "изменено тело",
  FILE_MOVED: "файл переехал",
};

// Сессия не хранится в localStorage: в окне Zelk она лежит в хранилище учётных данных системы,
// в браузере живёт только до перезагрузки страницы.
function loadSettings() {
  const saved = JSON.parse(localStorage.getItem("zelk-settings") || "{}");
  return {
    server: serverOrigin(saved.server || "") || "http://127.0.0.1:8765",
    token: "",
    showFixtures: saved.showFixtures === true,
    theme: saved.theme === "light" || saved.theme === "dark" ? saved.theme : "auto",
  };
}

// Адрес сервера как источник `схема://хост:порт`. Сессия хранится и отправляется только ему.
function serverOrigin(text: string): string | null {
  try {
    const url = new URL(text.trim());
    if (url.protocol !== "http:" && url.protocol !== "https:") return null;
    if (url.username || url.password || !url.hostname) return null;
    return url.origin;
  } catch {
    return null;
  }
}

function resolveTheme(choice, date = new Date()) {
  if (choice === "light" || choice === "dark") return choice;
  const hour = date.getHours();
  return hour >= 7 && hour < 20 ? "light" : "dark";
}

function isFixture(item) {
  const name = item.name || "";
  const root = item.root || "";
  return name.startsWith("Zelk_mcp-test") || name.startsWith("rel-") || /[\\/]Temp[\\/]/i.test(root);
}

function shortPath(path) {
  if (!path) return "";
  const parts = path.replace(/\\/g, "/").split("/").filter(Boolean);
  return parts.length > 3 ? `…/${parts.slice(-3).join("/")}` : path;
}

function kindLabel(item) {
  return KIND[`${item.kind}/${item.subkind}`] || `${item.kind}/${item.subkind}`;
}

function edgeLabel(kind) {
  return kind === "CALLS" ? "вызывает" : kind;
}

function statusLabel(status) {
  return LANGUAGE_STATUS[status] || status;
}

async function readJson(response: Response): Promise<any> {
  const text = await response.text();
  try {
    return JSON.parse(text);
  } catch {
    if (response.status === 401) {
      return { error: "Нужен вход: логин и пароль.", status: 401 };
    }
    if (response.status === 403) {
      return { error: text || "Недостаточно прав для этого действия.", status: 403 };
    }
    return { error: text || `HTTP ${response.status}`, status: response.status };
  }
}

function inDesktop() {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

export default function App() {
  const [settings, setSettings] = useState(loadSettings);
  const [screen, setScreen] = useState("search");
  const [projects, setProjects] = useState<Project[]>([]);
  const [projectId, setProjectId] = useState(() => localStorage.getItem("zelk-project") || "");
  const [filter, setFilter] = useState("");
  const [root, setRoot] = useState("");
  const [title, setTitle] = useState("");
  const [job, setJob] = useState<Job | null>(null);
  const [versions, setVersions] = useState<VersionRow[]>([]);
  const [deletingVersion, setDeletingVersion] = useState<number | null>(null);
  const [deletingProject, setDeletingProject] = useState<string | null>(null);
  const [picked, setPicked] = useState<number[]>([]);
  const [diff, setDiff] = useState<SymbolChange[] | { error: string } | null>(null);
  const [query, setQuery] = useState("");
  const [hits, setHits] = useState(null);
  const [searching, setSearching] = useState(false);
  const [detail, setDetail] = useState(null);
  const [detailId, setDetailId] = useState(null);
  const [quality, setQuality] = useState(null);
  const [layerBranch, setLayerBranch] = useState("");
  const [status, setStatus] = useState(null);
  const [fieldError, setFieldError] = useState("");
  const [workError, setWorkError] = useState("");
  const [toast, setToast] = useState("");
  const [toastOk, setToastOk] = useState(true);
  const [menu, setMenu] = useState(null);
  const [online, setOnline] = useState(false);
  const ask = useAsk();
  const readyFor = useRef("");
  const [serverDraft, setServerDraft] = useState(settings.server);
  const deletingLock = useRef(false);
  const deletingProjectLock = useRef(false);
  // Открытый сейчас проект: долгие запросы сверяются с ним, когда приходит ответ.
  const openProjectId = useRef(projectId);
  openProjectId.current = projectId;

  const project = projects.find((item) => item.id === projectId) || null;
  const showFixtures = settings.showFixtures;
  const [ides, setIdes] = useState<IdeStatus>({ cursor: false, codex: false, claude: false });
  const [loginName, setLoginName] = useState("");
  const [loginPassword, setLoginPassword] = useState("");
  const [who, setWho] = useState("");
  const [isAdmin, setIsAdmin] = useState(false);
  const [needsAdmin, setNeedsAdmin] = useState(false);
  const [signedIn, setSignedIn] = useState(false);
  const authGeneration = useRef(0);
  // Последний запрос каждого вида: ответ более раннего, пришедший позже, не показывается.
  const latest = useRef({ search: 0, symbol: 0, diff: 0, quality: 0 });
  const [loginError, setLoginError] = useState("");

  useEffect(() => {
    const saved = JSON.parse(localStorage.getItem("zelk-settings") || "{}");
    const legacyToken = typeof saved.token === "string" ? saved.token : "";
    if (!inDesktop()) {
      if (legacyToken) setSettings((current) => ({ ...current, token: legacyToken }));
      return;
    }
    if (!saved.server) {
      window.__TAURI_INTERNALS__.invoke("installed_server").then((server) => {
        if (server) switchServer(server);
      }).catch((error) => {
        showToast(`Адрес установленного сервера не прочитан: ${String(error && error.message || error)}`, false);
      });
    }
    window.__TAURI_INTERNALS__.invoke("ide_status").then((body) => {
      if (body) setIdes({ cursor: Boolean(body.cursor), codex: Boolean(body.codex), claude: Boolean(body.claude) });
    }).catch((error) => {
      showToast(`Список программ не прочитан: ${String(error && error.message || error)}`, false);
    });
  }, []);

  async function setIde(name: IdeName, enabled: boolean) {
    if (!inDesktop()) {
      showToast("Галки записываются в окне Zelk.", false);
      return;
    }
    setIdes((current) => ({ ...current, [name]: enabled }));
    try {
      await window.__TAURI_INTERNALS__.invoke("ide_set", { ide: name, enabled });
      showToast(enabled ? "Zelk добавлен в эту программу." : "Zelk убран из этой программы.");
    } catch (error) {
      setIdes((current) => ({ ...current, [name]: !enabled }));
      showToast(String(error && error.message || error), false);
    }
  }

  async function writeToken() {
    if (!inDesktop()) {
      showToast("Токен записывается в окне Zelk.", false);
      return;
    }
    if (!project) {
      showToast("Сначала выберите проект.", false);
      return;
    }
    const server = settings.server;
    try {
      const known = await window.__TAURI_INTERNALS__.invoke("local_root_get", { server, projectId: project.id });
      if (!known && !(await chooseLocalRoot())) return;
    } catch (error) {
      showToast(String(error && error.message || error), false);
      return;
    }
    const body: ProjectToken | { error: string } = await api(`/api/projects/${project.id}/token`, { method: "POST" });
    if (!body || isApiError(body)) {
      showToast((body && isApiError(body) && body.error) || "Сервер не выдал токен.", false);
      return;
    }
    try {
      const root: string = await window.__TAURI_INTERNALS__.invoke("write_project_token", {
        server,
        token: body.token,
        projectId: body.project_id,
        mcpUrl: body.mcp_url,
        mcpPort: body.mcp_port,
        mcpScheme: body.mcp_scheme,
        stacks: Array.isArray(body.stacks) ? body.stacks : [],
      });
      showToast(`Токен записан в ${root}: .mcpgraph и .cursor/mcp.json. Обновите MCP в Cursor, и агент увидит инструменты.`);
    } catch (error) {
      showToast(String(error && error.message || error), false);
    }
  }

  /** Папка рабочей копии выбранного проекта на этой машине: путь на сервере здесь не годится. */
  async function chooseLocalRoot(): Promise<boolean> {
    if (!inDesktop() || !project) return false;
    const { open } = await import("@tauri-apps/plugin-dialog");
    const picked = await open({ directory: true, multiple: false, title: `Рабочая копия «${project.name}» на этом компьютере` });
    if (typeof picked !== "string" || !picked) return false;
    try {
      const saved: string = await window.__TAURI_INTERNALS__.invoke("local_root_set", { server: settings.server, projectId: project.id, root: picked });
      showToast(`Папка проекта на этом компьютере: ${saved}`);
      return true;
    } catch (error) {
      showToast(String(error && error.message || error), false);
      return false;
    }
  }

  function headers() {
    return settings.token ? { Authorization: `Bearer ${settings.token}` } : {};
  }

  async function api(path: string, options?: RequestInit): Promise<any> {
    const response = await fetch(`${settings.server}${path}`, {
      ...options,
      headers: { "Content-Type": "application/json", ...headers(), ...(options && options.headers) },
    });
    return readJson(response);
  }

  function showToast(text, ok = true) {
    setToastOk(ok);
    setToast(text || "");
  }

  async function refreshProjects(prefer?: string) {
    try {
      const body = await api("/api/projects");
      if (body.error || !Array.isArray(body)) {
        setOnline(false);
        if (body && body.status === 401) {
          setSignedIn(false);
          setSettings((current) => ({ ...current, token: "" }));
          saveToken(settings.server, "");
        }
        return;
      }
      setOnline(true);
      setProjects(body);
      const visible = body.filter((item) => !(!showFixtures && isFixture(item)));
      const next = prefer || openProjectId.current;
      if (next && visible.some((item) => item.id === next)) setProjectId(next);
      else setProjectId(visible.length === 1 ? visible[0].id : "");
    } catch {
      setOnline(false);
    }
  }

  useEffect(() => {
    const { token, ...rest } = settings;
    localStorage.setItem("zelk-settings", JSON.stringify(rest));
  }, [settings]);

  // Сессия читается из хранилища для того сервера, который сейчас выбран, и только ему отправляется.
  useEffect(() => {
    setServerDraft(settings.server);
    if (!inDesktop()) return;
    const server = settings.server;
    let live = true;
    window.__TAURI_INTERNALS__.invoke("panel_token_get", { server }).then((stored) => {
      if (live && stored) setSettings((current) => (current.server === server && !current.token ? { ...current, token: stored } : current));
    }).catch((error) => {
      if (live) showToast(`Сессия не прочитана: ${String(error && error.message || error)}`, false);
    });
    return () => {
      live = false;
    };
  }, [settings.server]);

  function saveToken(server: string, token: string) {
    if (!inDesktop()) return;
    window.__TAURI_INTERNALS__.invoke("panel_token_set", { server, token }).catch((error) => {
      showToast(`Сессия не сохранена: ${String(error && error.message || error)}`, false);
    });
  }

  // Смена адреса сбрасывает сессию до первого запроса к новому серверу.
  function switchServer(text: string): string | null {
    const server = serverOrigin(text);
    if (!server) return null;
    setSettings((current) => (current.server === server ? current : { ...current, server, token: "" }));
    return server;
  }

  function applyServer() {
    const server = switchServer(serverDraft);
    if (!server) {
      showToast("Адрес сервера: http:// или https:// и имя хоста.", false);
      return;
    }
    if (server !== settings.server) {
      setSignedIn(false);
      setIsAdmin(false);
      setWho("");
      setProjects([]);
    }
  }

  useEffect(() => {
    const apply = () => {
      document.documentElement.dataset.theme = resolveTheme(settings.theme);
    };
    apply();
    if (settings.theme !== "auto") return;
    const timer = setInterval(apply, 60000);
    return () => clearInterval(timer);
  }, [settings.theme]);

  useEffect(() => {
    if (!toast || deletingVersion !== null || deletingProject !== null) return;
    const timer = setTimeout(() => setToast(""), 4000);
    return () => clearTimeout(timer);
  }, [toast, deletingVersion, deletingProject]);

  useEffect(() => {
    if (screen === "projects") return;
    setFieldError("");
  }, [screen]);

  useEffect(() => {
    setWorkError("");
  }, [screen, projectId]);

  useEffect(() => {
    if (projectId) localStorage.setItem("zelk-project", projectId);
  }, [projectId]);

  // Каждый вход, выход и смена сервера или сессии начинают новое поколение: ответ о состоянии
  // входа, запрошенный в прежнем поколении, отбрасывается.
  useEffect(() => {
    const generation = ++authGeneration.current;
    const abort = new AbortController();
    fetch(`${settings.server}/api/auth/status`, { headers: settings.token ? { Authorization: `Bearer ${settings.token}` } : {}, signal: abort.signal })
      .then((response) => response.json())
      .then((body) => {
        if (generation !== authGeneration.current) return;
        setNeedsAdmin(Boolean(body && body.needs_admin));
        if (body && body.login) {
          setSignedIn(true);
          setWho(body.display_name || body.login);
          setIsAdmin(Boolean(body.is_admin));
        } else {
          setSignedIn(false);
          setIsAdmin(false);
        }
      })
      .catch(() => {
        if (generation === authGeneration.current) setSignedIn(false);
      });
    return () => abort.abort();
  }, [settings.server, settings.token]);

  useEffect(() => {
    if (!signedIn) return;
    refreshProjects();
  }, [settings.server, settings.token, showFixtures, signedIn]);

  useEffect(() => {
    if (!projects.length) return;
    const visible = projects.filter((item) => !(!showFixtures && isFixture(item)));
    if (projectId && visible.some((item) => item.id === projectId)) return;
    setProjectId(visible.length === 1 ? visible[0].id : "");
  }, [showFixtures, projects, projectId]);

  useEffect(() => {
    if (!projectId || !signedIn) return;
    let stop = false;
    const tick = () => api(`/api/projects/${projectId}/jobs`)
      .then((body) => {
        if (stop) return;
        if (body && body.phase) setJob(body);
        else setJob({ phase: "failed", message: "", error: (body && body.error) || "сервер не ответил о ходе индексации" });
      })
      .catch((err) => { if (!stop) setJob({ phase: "failed", error: String(err) }); });
    tick();
    const timer = setInterval(tick, 1500);
    return () => { stop = true; clearInterval(timer); };
  }, [projectId, settings.server, settings.token, signedIn]);

  useEffect(() => {
    if (!project || !job?.phase) return;
    const mark = `${project.id}:${job.phase}:${job.message || ""}`;
    const previous = readyFor.current;
    readyFor.current = mark;
    if (!previous.startsWith(`${project.id}:`)) return;
    if (job.phase === "ready" && previous !== mark) showToast("Каталог прочитан.");
  }, [job, project]);

  useEffect(() => {
    setVersions([]);
    setPicked([]);
    setDiff(null);
  }, [projectId]);

  useEffect(() => {
    if (!projectId || screen !== "versions") return;
    reloadVersions();
  }, [projectId, screen, job && job.phase]);

  async function reloadQuality() {
    if (!projectId) return;
    const ticket = ++latest.current.quality;
    let body;
    try {
      body = await api(`/api/projects/${projectId}/quality`);
    } catch (err) {
      body = { error: String(err) };
    }
    if (ticket === latest.current.quality && openProjectId.current === projectId) setQuality(body);
  }

  useEffect(() => {
    if (!projectId || screen !== "quality") return;
    reloadQuality();
  }, [projectId, screen, job && job.phase]);

  useEffect(() => {
    setLayerBranch(project && project.gitlab ? project.gitlab.branch : "main");
  }, [projectId, project && project.gitlab && project.gitlab.branch]);

  useEffect(() => {
    if (screen !== "settings") return;
    api("/api/status").then(setStatus).catch((err) => setStatus({ ok: false, database_error: String(err) }));
  }, [screen, settings.server, settings.token]);

  const visible = useMemo(() => {
    const needle = filter.trim().toLowerCase();
    return projects.filter((item) => {
      if (!showFixtures && isFixture(item)) return false;
      if (!needle) return true;
      return `${item.name} ${item.root}`.toLowerCase().includes(needle);
    });
  }, [projects, filter, showFixtures]);

  async function openPath(path, name) {
    const body = await api("/api/projects", { method: "POST", body: JSON.stringify({ root: path, name: name || undefined }) });
    if (body.error) {
      setFieldError(body.error);
      return;
    }
    setFieldError("");
    setProjectId(body.id);
    setScreen("search");
    refreshProjects(body.id);
  }

  async function openProject(event) {
    event.preventDefault();
    if (!root.trim()) {
      setFieldError("Впишите путь к папке или выберите её.");
      return;
    }
    await openPath(root.trim(), title.trim());
  }

  async function chooseFolder() {
    setScreen("projects");
    if (!inDesktop()) {
      setFieldError("В этом окне впишите путь к папке.");
      return;
    }
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const picked = await open({ directory: true, multiple: false, title: "Папка с кодом" });
      if (typeof picked !== "string" || !picked) return;
      setRoot(picked);
      await openPath(picked, title.trim());
    } catch (err) {
      setFieldError(String(err));
    }
  }

  async function search(event) {
    event.preventDefault();
    if (!projectId) return;
    setDetail(null);
    setDetailId(null);
    if (query.trim().length < 2) {
      setHits({ hint: "Нужно хотя бы 2 буквы." });
      return;
    }
    setSearching(true);
    const ticket = ++latest.current.search;
    let body;
    try {
      body = await api(`/api/projects/${projectId}/symbols?q=${encodeURIComponent(query.trim())}`);
    } catch (err) {
      body = { error: String(err) };
    }
    if (ticket !== latest.current.search) return;
    setSearching(false);
    if (openProjectId.current === projectId) setHits(body);
  }

  async function openSymbol(item) {
    setDetailId(item.id);
    setDetail({ loading: true });
    const ticket = ++latest.current.symbol;
    let body;
    try {
      body = await api(`/api/projects/${projectId}/symbols/${item.id}`);
    } catch (err) {
      body = { error: String(err) };
    }
    if (ticket === latest.current.symbol && openProjectId.current === projectId) setDetail(body);
  }

  async function reloadVersions() {
    if (!projectId) return null;
    const next = await api(`/api/projects/${projectId}/versions`);
    if (openProjectId.current !== projectId) return next;
    if (Array.isArray(next)) {
      setVersions(next);
      return next;
    }
    if (next && next.error) setWorkError(next.error);
    return next;
  }

  function versionAlreadyGone(text: string) {
    const lower = text.toLowerCase();
    return lower.includes("не найдена") || lower.includes("not found");
  }

  async function rollback(versionId) {
    if (!(await ask.confirm("Сделать эту версию текущей? Файлы проекта не меняются."))) return;
    const body = await api(`/api/projects/${projectId}/rollback`, { method: "POST", body: JSON.stringify({ version_id: versionId }) });
    if (body.error) setWorkError(body.error);
    else { setWorkError(""); showToast("Текущая версия сдвинута. Это не меняет файлы."); }
    await reloadVersions();
  }

  async function removeVersion(item) {
    if (deletingLock.current) return;
    if (item.current) {
      showToast(`V${item.number} — текущая сборка. Сначала сделайте текущей другую.`, false);
      return;
    }
    if (!(await ask.confirm(`Удалить V${item.number}? Это запись графа. Файлы проекта не меняются.`))) return;
    deletingLock.current = true;
    setDeletingVersion(item.id);
    setWorkError("");
    showToast(`V${item.number} удаляется. У большого проекта это занимает до пары минут.`);
    const poll = window.setInterval(() => { reloadVersions().catch(() => {}); }, 1500);
    try {
      const body = await api(`/api/projects/${projectId}/versions/${item.id}`, { method: "DELETE" });
      const error = body && body.error ? String(body.error) : "";
      const sameProject = openProjectId.current === projectId;
      if (error && !versionAlreadyGone(error)) {
        if (sameProject) setWorkError(error);
        showToast(error, false);
      } else {
        if (sameProject) {
          setWorkError("");
          setPicked((current) => current.filter((id) => id !== item.id));
          setDiff(null);
        }
        showToast(error ? `V${item.number} уже удалена.` : `V${item.number} удалена. Файлы не меняются.`);
      }
    } catch (err) {
      const text = String(err);
      if (openProjectId.current === projectId) setWorkError(text);
      showToast(text, false);
    } finally {
      window.clearInterval(poll);
      try {
        await reloadVersions();
      } catch {
        /* список перечитается при следующем открытии вкладки */
      }
      deletingLock.current = false;
      setDeletingVersion(null);
    }
  }

  async function pin(item) {
    const body = await api(`/api/projects/${projectId}/versions/${item.id}/pin`, { method: "POST", body: JSON.stringify({ pinned: !item.pinned }) });
    if (isApiError(body)) {
      setWorkError(body.error);
      showToast(body.error, false);
      return;
    }
    setWorkError("");
    showToast(item.pinned ? `V${item.number} откреплена.` : `V${item.number} закреплена. Её нельзя удалить, пока она закреплена.`);
    await reloadVersions();
  }

  async function apply(kind) {
    const branch = kind === "gitlab" ? (layerBranch.trim() || "main") : undefined;
    const body = await api(`/api/projects/${projectId}/apply`, { method: "POST", body: JSON.stringify({ kind, branch }) });
    if (body.error) setWorkError(body.error);
    else { setWorkError(""); showToast(kind === "gitlab" ? "Слой ветки сдвинут. Это не меняет файлы." : "Каталог перечитывается. Файлы не меняются."); }
  }

  function togglePick(id) {
    latest.current.diff++;
    setPicked((current) => {
      if (current.includes(id)) return current.filter((item) => item !== id);
      return [...current, id].slice(-2);
    });
    setDiff(null);
  }

  async function compare() {
    if (picked.length < 2) return;
    const ticket = ++latest.current.diff;
    const body = await api(`/api/projects/${projectId}/diff?base=${picked[0]}&head=${picked[1]}`);
    if (ticket !== latest.current.diff || openProjectId.current !== projectId) return;
    setDiff(body.error ? { error: body.error } : body);
  }

  const running = job && job.phase && job.phase !== "idle" && job.phase !== "ready" && job.phase !== "failed";
  const failed = job && job.phase === "failed";
  const percent = running && job.total > 0 ? Math.min(100, Math.round((job.done / job.total) * 100)) : null;
  const showFolder = screen === "projects" || (!project && screen !== "settings");
  const showWork = project && !showFolder && screen !== "settings";
  const hasCard = Boolean(detail);

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    const onKey = (event) => { if (event.key === "Escape") close(); };
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [menu]);

  async function reindex(item) {
    setMenu(null);
    selectProject(item.id);
    const body = await api(`/api/projects/${item.id}/apply`, { method: "POST", body: JSON.stringify({ kind: "directory" }) });
    if (body.error) showToast(body.error, false);
    else showToast("Каталог перечитывается. Файлы не меняются.");
  }

  async function removeProject(item) {
    setMenu(null);
    if (deletingProjectLock.current) return;
    if (!(await ask.confirm(`Убрать «${item.name}» из списка Zelk? Файлы в папке останутся на диске.`))) return;
    deletingProjectLock.current = true;
    setDeletingProject(item.id);
    showToast(`«${item.name}» убирается из списка. У большого проекта это занимает до пары минут.`);
    try {
      const body = await api(`/api/projects/${item.id}`, { method: "DELETE" });
      if (body.error) {
        showToast(body.error, false);
      } else {
        setProjects((current) => current.filter((row) => row.id !== item.id));
        if (openProjectId.current === item.id) {
          setProjectId("");
          setScreen("search");
        }
        showToast(`«${item.name}» убран из списка. Файлы не менялись.`);
      }
    } catch (err) {
      showToast(String(err), false);
    } finally {
      await refreshProjects();
      deletingProjectLock.current = false;
      setDeletingProject(null);
    }
  }

  function openMenu(event, item) {
    event.preventDefault();
    event.stopPropagation();
    const width = 220;
    const height = 80;
    const x = Math.max(8, Math.min(event.clientX, window.innerWidth - width - 8));
    const y = Math.max(8, Math.min(event.clientY, window.innerHeight - height - 8));
    setMenu({ x, y, project: item });
  }

  function connected(id: string) {
    setProjectId(id);
    setScreen("search");
    setHits(null);
    setDetail(null);
    setDetailId(null);
    refreshProjects(id);
  }

  function selectProject(id) {
    setProjectId(id);
    setScreen("search");
    setHits(null);
    setDetail(null);
    setDetailId(null);
  }

  async function enter(event) {
    event.preventDefault();
    setLoginError("");
    const server = switchServer(serverDraft);
    if (!server) {
      setLoginError("Адрес сервера: http:// или https:// и имя хоста.");
      return;
    }
    const generation = ++authGeneration.current;
    try {
      const response = await fetch(`${server}/api/auth/login`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify({ login: loginName.trim(), password: loginPassword }),
      });
      const body = await readJson(response);
      if (generation !== authGeneration.current) return;
      if (!response.ok || !body.token) {
        setLoginError(body.error || "Неверный логин или пароль.");
        return;
      }
      setSettings((current) => ({ ...current, server, token: body.token }));
      saveToken(server, body.token);
      setWho(body.display_name || body.login);
      setIsAdmin(Boolean(body.is_admin));
      setSignedIn(true);
      setLoginPassword("");
    } catch (error) {
      setLoginError(String(error && error.message || error));
    }
  }

  async function leave() {
    ++authGeneration.current;
    try {
      await api("/api/auth/logout", { method: "POST" });
    } catch {
      /* выход всё равно очищает сессию окна */
    }
    setSettings((current) => ({ ...current, token: "" }));
    saveToken(settings.server, "");
    setSignedIn(false);
    setIsAdmin(false);
    setWho("");
    setProjects([]);
  }

  if (!signedIn) {
    return (
      <div className="shell">
        <div className="main">
          <section className="page">
            <h1>Вход в Zelk</h1>
            {needsAdmin ? <p className="lead">Администратор ещё не создан. На машине сервера выполните Zelk-service create-admin.</p> : <p className="lead">Введите логин и пароль.</p>}
            <form onSubmit={enter} className="open">
              <label>Адрес сервера<input value={serverDraft} onChange={(event) => setServerDraft(event.target.value)} /></label>
              <label>Логин<input value={loginName} onChange={(event) => setLoginName(event.target.value)} autoComplete="username" /></label>
              <label>Пароль<input type="password" value={loginPassword} onChange={(event) => setLoginPassword(event.target.value)} autoComplete="current-password" /></label>
              {loginError ? <p className="field-error">{loginError}</p> : null}
              <button type="submit" className="primary">Войти</button>
            </form>
          </section>
        </div>
      </div>
    );
  }

  return (
    <div className="shell" onContextMenu={(event) => { if ((event.target as HTMLElement).closest("input, textarea")) return; event.preventDefault(); }}>
      <aside>
        <div className="brand">Zelk</div>
        {isAdmin ? <button type="button" className="primary block" onClick={() => setScreen("projects")}>Открыть папку</button> : null}
        <input aria-label="Найти в списке" placeholder="Найти в списке" value={filter} onChange={(event) => setFilter(event.target.value)} />
        <div className="project-list">
          {visible.length === 0 ? <p className="empty">Папок пока нет.</p> : null}
          {visible.map((item) => (
            <button key={item.id} type="button" className={item.id === projectId ? "project active" : "project"} title={`${item.name}\n${item.root}`} onClick={() => selectProject(item.id)} onContextMenu={(event) => openMenu(event, item)}>
              <strong>{item.name}</strong>
              <span>{deletingProject === item.id ? "Удаляется…" : shortPath(item.root)}</span>
            </button>
          ))}
        </div>
        <button type="button" className={screen === "settings" ? "nav active" : "nav"} onClick={() => setScreen("settings")}>Настройки</button>
        <p className={online ? "status ok" : "status bad"}><span className="dot" />{online ? "на связи" : "нет связи"}</p>
      </aside>
      <div className="main">
        {showFolder && isAdmin ? (
          <section id="projects" className="page">
            <h1>{project ? "Другая папка" : "Откройте папку с кодом"}</h1>
            <p className="lead">Сервер прочитает исходники и соберёт граф. Сами файлы он не меняет.</p>
            <button type="button" className="primary" onClick={chooseFolder}>Выбрать папку</button>
            <form onSubmit={openProject} className="open">
              <label>Путь к папке<input value={root} onChange={(event) => setRoot(event.target.value)} placeholder="D:\проекты\магазин" /></label>
              {fieldError ? <p className="field-error">{fieldError}</p> : null}
              <label>Имя в списке<input value={title} onChange={(event) => setTitle(event.target.value)} placeholder="Как в папке, если пусто" /></label>
              <button type="submit" className="quiet">Открыть по пути</button>
            </form>
            <details className="extra">
              <summary>Подключить репозиторий GitLab</summary>
              <GitlabConnect api={api} notify={showToast} onConnected={connected} />
            </details>
          </section>
        ) : null}
        {showFolder && !isAdmin ? (
          <section className="page">
            <h1>Ваши проекты</h1>
            <p className="lead">Выберите проект слева. Открывать папки и подключать GitLab может администратор.</p>
          </section>
        ) : null}

        {showWork ? (
          <header>
            <h1>{project.name}</h1>
            <p>{project.root}</p>
          </header>
        ) : null}
        {showWork && (running || failed) ? (
          <div className={failed ? "job bad" : "job"}>
            <div className="job-line"><b>{failed ? "Ошибка" : "Читаем каталог"}</b><span>{job.message}</span></div>
            {percent !== null ? <div className="bar"><div style={{ width: `${percent}%` }} /></div> : null}
            {job.error ? <pre>{job.error}</pre> : failed && job.last_failure ? <pre>{job.last_failure}</pre> : null}
          </div>
        ) : null}

        {showWork ? (
          <nav className="subnav">
            <button type="button" className={screen === "search" ? "active" : ""} onClick={() => setScreen("search")}>Поиск</button>
            <button type="button" className={screen === "versions" ? "active" : ""} onClick={() => setScreen("versions")}>Версии</button>
            <button type="button" className={screen === "quality" ? "active" : ""} onClick={() => setScreen("quality")}>Качество</button>
          </nav>
        ) : null}

        {showWork && screen === "search" ? (
          <section id="search">
            <form onSubmit={search} className="search">
              <input value={query} onChange={(event) => setQuery(event.target.value)} placeholder="Имя функции или модуля" aria-label="Имя функции или модуля" />
              <button type="submit" className="primary" disabled={searching}>{searching ? "Ищем…" : "Найти"}</button>
            </form>
            {hits && hits.hint ? <p className="empty">{hits.hint}</p> : null}
            {hits && hits.error ? <div className="banner">{hits.error}</div> : null}
            {hits && !hits.error && !hits.hint && hits.items && hits.items.length === 0 ? <p className="empty">В текущей версии такого имени нет.</p> : null}
            {hits && hits.items && hits.items.length > 0 ? (
              <div className={hasCard ? "work with-card" : "work"}>
                <ul className="hits">
                  {hits.items.map((item) => (
                    <li key={item.id}>
                      <button type="button" className={detailId === item.id ? "hit active" : "hit"} title={`${item.fqn}\n${item.path}`} onClick={() => openSymbol(item)}>
                        <strong>{item.fqn}</strong>
                        <span className="where">{item.path}{item.start_line ? `:${item.start_line}` : ""}</span>
                        <span className="pill">{kindLabel(item)}</span>
                      </button>
                    </li>
                  ))}
                </ul>
                {detail && detail.loading ? <p className="empty">Открываем карточку…</p> : null}
                {detail && detail.error ? <div className="banner">{detail.error}</div> : null}
                {detail && detail.symbol ? (
                  <article className="card">
                    <h2>{detail.symbol.fqn}</h2>
                    <p className="where">{kindLabel(detail.symbol)} · {detail.symbol.path}{detail.symbol.start_line ? `:${detail.symbol.start_line}` : ""}</p>
                    {detail.symbol.signature ? <pre>{detail.symbol.signature}</pre> : null}
                    {detail.doc_comment ? <p>{detail.doc_comment}</p> : null}
                    <EdgeList title="Кого вызывает" rows={detail.outgoing} total={detail.outgoing_total} />
                    <EdgeList title="Кто вызывает" rows={detail.incoming} total={detail.incoming_total} />
                  </article>
                ) : null}
              </div>
            ) : null}
          </section>
        ) : null}

        {showWork && screen === "versions" ? (
          <section id="versions">
            <p className="lead">Перечитать заново читает каталог. Сдвиг версии двигает указатель графа и не меняет файлы.</p>
            <div className="actions">
              <button type="button" className="primary" onClick={() => apply("directory")}>Перечитать каталог</button>
              <button type="button" className="quiet" onClick={compare} disabled={picked.length < 2}>Сравнить</button>
              {picked.length < 2 ? <span className="hint">Отметьте две версии</span> : null}
            </div>
            {workError ? <p className="banner">{workError}</p> : null}
            {deletingVersion !== null ? <p className="banner">Версия удаляется. Список обновится сам, когда база закончит.</p> : null}
            <table>
              <thead><tr><th></th><th>Версия</th><th>Состояние</th><th>Символы</th><th>Связи</th><th></th></tr></thead>
              <tbody>
                {versions.map((item) => (
                  <tr key={item.id} className={item.current ? "current" : ""}>
                    <td><input type="checkbox" checked={picked.includes(item.id)} onChange={() => togglePick(item.id)} aria-label={`сравнить V${item.number}`} /></td>
                    <td>V{item.number}{item.current ? " · текущая" : ""}{item.pinned ? " · закреплена" : ""}</td>
                    <td>
                      {item.status === "ready" ? "готова" : item.status === "failed" ? "ошибка" : item.status}
                      {item.comment ? <span className="note" title={item.comment}>{item.comment}</span> : null}
                    </td>
                    <td>{item.symbols}</td>
                    <td>{item.edges}</td>
                    <td>
                      <div className="row-actions">
                        <button type="button" className="quiet" disabled={deletingVersion !== null} onClick={() => rollback(item.id)}>Сделать текущей</button>
                        <button type="button" className="quiet" disabled={deletingVersion !== null} onClick={() => pin(item)}>{item.pinned ? "Открепить" : "Закрепить"}</button>
                        <button type="button" className="quiet danger" disabled={item.pinned || item.current || deletingVersion !== null} title={item.pinned ? "Сначала открепите версию." : item.current ? "Текущую версию удалить нельзя." : undefined} onClick={() => removeVersion(item)}>{deletingVersion === item.id ? "Удаляется…" : "Удалить"}</button>
                      </div>
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
            {versions.length === 0 ? <p className="empty">Готовых версий ещё нет. Сначала прочитайте каталог.</p> : null}
            {diff && isApiError(diff) ? <div className="banner">{diff.error}</div> : null}
            {Array.isArray(diff) ? (
              <ul className="hits">
                {diff.length === 0 ? <li>Отличий нет.</li> : diff.map((item, index) => (
                  <li key={index}><span className="pill">{CHANGE[item.change] || item.change}</span><code>{item.after || item.before}</code><span>{item.path}</span></li>
                ))}
              </ul>
            ) : null}
            <details className="extra">
              <summary>Дополнительно</summary>
              {project.gitlab ? <p className="lead">Репозиторий: <code>{project.gitlab.url}</code>, ветка <code>{project.gitlab.branch}</code>.</p> : <p className="lead">Эта папка не связана с репозиторием GitLab.</p>}
              <p>Слой ветки сдвигается на её последний принятый коммит. Файлы каталога это не меняет.</p>
              <div className="actions">
                <label className="inline-field">Ветка<input value={layerBranch} onChange={(event) => setLayerBranch(event.target.value)} placeholder="main" /></label>
                <button type="button" className="quiet" onClick={() => apply("gitlab")}>Сдвинуть слой ветки</button>
              </div>
              {isAdmin ? (
                <>
                  <h3>Подключить другой репозиторий</h3>
                  <GitlabConnect api={api} notify={showToast} onConnected={connected} />
                </>
              ) : null}
            </details>
          </section>
        ) : null}

        {showWork && screen === "quality" ? (
          <section id="quality">
            <p className="lead">Как разобрана текущая версия по языкам.</p>
            <QualityTools api={api} projectId={project.id} notify={showToast} onSaved={reloadQuality} onReindex={() => apply("directory")} />
            {quality && quality.error ? <div className="banner">{quality.error}</div> : null}
            <div className="langs">
              {quality && quality.languages ? quality.languages.map((item) => (
                <div className="lang" key={`${item.language}-${item.semantic_status}`}>
                  <strong>{item.language}</strong>
                  <span className={`pill ${item.semantic_status === "complete" ? "ok" : item.semantic_status === "failed" ? "bad" : ""}`}>{statusLabel(item.semantic_status)}</span>
                  <p>{item.user_action || item.reason || ""}</p>
                </div>
              )) : null}
            </div>
            {quality && quality.languages && quality.languages.length === 0 ? <p className="empty">В текущей версии ещё нечего разбирать.</p> : null}
          </section>
        ) : null}

        {screen === "settings" ? (
          <section id="settings" className="page">
            <h1>Настройки</h1>
            <div className="group">
              <h2>Оформление</h2>
              <div className="segment" role="radiogroup" aria-label="Оформление">
                {[["auto", "Как на улице"], ["light", "Светлая"], ["dark", "Тёмная"]].map(([id, label]) => (
                  <button key={id} type="button" aria-pressed={settings.theme === id} onClick={() => setSettings({ ...settings, theme: id })}>{label}</button>
                ))}
              </div>
            </div>
            <div className="group">
              <h2>Сервер</h2>
              <p className={status && !status.ok ? "bad-line" : "lead"}>
                {!status ? "Проверяем сервер…" : status.ok ? "Работает на этой машине." : "Нет соединения с базой."}
              </p>
              {status ? (
                <details className="extra">
                  <summary>Подробности</summary>
                  <table className="rows">
                    <tbody>
                      <tr><th>Адрес</th><td>{status.address}</td></tr>
                      <tr><th>База</th><td>{status.database}{status.database_error ? ` — ${status.database_error}` : ""}</td></tr>
                      <tr><th>MCP</th><td>{status.mcp_port}</td></tr>
                    </tbody>
                  </table>
                </details>
              ) : null}
            </div>
            <div className="group">
              <h2>Программы</h2>
              <p className="lead">Одна запись на всю машину. Токен лежит в папке выбранного проекта, в файле .mcpgraph/token.</p>
              {([["cursor", "Cursor"], ["codex", "Codex"], ["claude", "Claude Desktop"]] as [IdeName, string][]).map(([id, label]) => (
                <label className="check" key={id}>
                  <input type="checkbox" checked={Boolean(ides[id])} disabled={!inDesktop()} onChange={(event) => setIde(id, event.target.checked)} /> {label}
                </label>
              ))}
              {inDesktop() ? null : <p className="lead">Галки работают в окне Zelk.</p>}
              <button type="button" className="quiet" onClick={writeToken}>Записать токен в выбранный проект</button>
              {inDesktop() ? <button type="button" className="quiet" onClick={() => void chooseLocalRoot()}>Папка проекта на этом компьютере…</button> : null}
            </div>
            {isAdmin ? (
              <details className="extra">
                <summary>База Zelk</summary>
                <DatabasePanel api={api} notify={showToast} ask={ask} />
              </details>
            ) : null}
            <div className="group">
              <h2>Вход</h2>
              <p className="lead">{who}{isAdmin ? " · администратор" : ""}</p>
              <button type="button" className="quiet" onClick={leave}>Выйти</button>
            </div>
            <details className="extra">
              <summary>Для отладки</summary>
              <label>Адрес сервера<input value={serverDraft} onChange={(event) => setServerDraft(event.target.value)} /></label>
              <button type="button" className="quiet" disabled={serverOrigin(serverDraft) === settings.server} onClick={applyServer}>Сменить сервер</button>
              <label className="check"><input type="checkbox" checked={showFixtures} onChange={(event) => setSettings({ ...settings, showFixtures: event.target.checked })} /> Показывать служебные проекты</label>
              <button type="button" className="quiet" onClick={() => { refreshProjects(); api("/api/status").then(setStatus); }}>Проверить связь</button>
            </details>
          </section>
        ) : null}
        {toast ? <p className={toastOk ? "toast" : "toast bad"} role="status">{toast}</p> : null}
        {ask.dialog}
        {menu ? (
          <div className="menu" role="menu" style={{ left: menu.x, top: menu.y }} onMouseDown={(event) => event.stopPropagation()}>
            <button type="button" role="menuitem" disabled={deletingProject === menu.project.id} onClick={() => reindex(menu.project)}>Перечитать каталог</button>
            {isAdmin ? <button type="button" role="menuitem" className="danger" disabled={deletingProject !== null} onClick={() => removeProject(menu.project)}>{deletingProject === menu.project.id ? "Удаляется…" : "Удалить из списка"}</button> : null}
          </div>
        ) : null}
      </div>
    </div>
  );
}

function EdgeList({ title, rows, total }) {
  if (!rows || rows.length === 0) return null;
  return (
    <div>
      <h3>{title}{total > rows.length ? ` · ${rows.length} из ${total}` : ""}</h3>
      <ul className="calls">
        {rows.map((row) => (
          <li key={`${row.other_id}-${row.line}-${row.path}`}>
            <span className="pill">{edgeLabel(row.edge_kind)}</span>
            <code title={row.other_fqn}>{row.other_fqn}</code>
            <span className="where" title={`${row.path}${row.line ? `:${row.line}` : ""}`}>{row.path}{row.line ? `:${row.line}` : ""}</span>
          </li>
        ))}
      </ul>
    </div>
  );
}
