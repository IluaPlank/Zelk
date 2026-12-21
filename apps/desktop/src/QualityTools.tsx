import { useEffect, useState } from "react";
import type { ProjectTools } from "./contracts";
import { isApiError } from "./contracts";

type Api = (path: string, options?: RequestInit) => Promise<any>;

/**
 * Настройки сборки проекта на экране «Качество»: доверие к проекту, Python для scip-python
 * и загрузка проверенных индексаторов. Значения хранятся на сервере в настройках проекта.
 */
export default function QualityTools({ api, projectId, notify, onSaved, onReindex }: {
  api: Api;
  projectId: string;
  notify: (text: string, ok?: boolean) => void;
  onSaved: () => void;
  onReindex: () => void;
}) {
  const [tools, setTools] = useState<ProjectTools | null>(null);
  const [error, setError] = useState("");
  const [python, setPython] = useState("");
  const [busy, setBusy] = useState("");
  const [changed, setChanged] = useState(false);

  async function load() {
    try {
      const body = await api(`/api/projects/${projectId}/tools`);
      if (isApiError(body)) {
        setError(body.error);
        setTools(null);
        return;
      }
      setError("");
      setTools(body);
      setPython(body.python.selected || "");
    } catch (err) {
      setError(String(err));
      setTools(null);
    }
  }

  useEffect(() => {
    setTools(null);
    setChanged(false);
    load();
  }, [projectId]);

  async function save(payload: Record<string, unknown>, done: string, key: string) {
    setBusy(key);
    try {
      const body = await api(`/api/projects/${projectId}/tools`, { method: "POST", body: JSON.stringify(payload) });
      if (isApiError(body)) {
        notify(body.error, false);
        return;
      }
      notify(done);
      setChanged(true);
      await load();
      onSaved();
    } catch (err) {
      notify(String(err), false);
    } finally {
      setBusy("");
    }
  }

  async function fetchTool(name: string) {
    setBusy(`fetch:${name}`);
    try {
      const body = await api(`/api/projects/${projectId}/tools/fetch`, { method: "POST", body: JSON.stringify({ name }) });
      if (isApiError(body)) {
        notify(body.error, false);
        return;
      }
      notify(body.message || "Индексатор скачан.");
      setChanged(true);
      await load();
      onSaved();
    } catch (err) {
      notify(String(err), false);
    } finally {
      setBusy("");
    }
  }

  if (error) return <div className="banner">{error}</div>;
  if (!tools) return <p className="empty">Читаем настройки сборки…</p>;

  const interpreters = tools.python.interpreters;
  const listed = interpreters.some((item) => item.path === python);

  return (
    <div className="group tools">
      <h2>Сборка проекта</h2>
      <label className="check">
        <input
          type="checkbox"
          checked={tools.trust_build}
          disabled={busy === "trust"}
          onChange={(event) => save({ save: "trust", trust: event.target.checked }, event.target.checked ? "Проект отмечен как доверенный." : "Доверие к проекту снято.", "trust")}
        />
        Доверять проекту
      </label>
      <p className="lead">Индексаторы, которым нужна сборка, смогут запускать код проекта. Включайте только для своих папок.</p>

      <h2>Python</h2>
      {interpreters.length === 0 && !python ? <p className="empty">Python на компьютере не найден.</p> : (
        <div className="actions">
          <select aria-label="Интерпретатор Python" value={python} onChange={(event) => setPython(event.target.value)}>
            {!listed && python ? <option value={python}>{python} — не запускается</option> : null}
            {interpreters.map((item) => (
              <option key={item.path} value={item.path}>{item.label}{item.default ? " · по умолчанию" : ""} — {item.path}</option>
            ))}
          </select>
          <button
            type="button"
            className="quiet"
            disabled={busy === "python" || !python || python === tools.python.saved}
            onClick={() => save({ save: "python", interpreter: python }, "Python для проекта сохранён.", "python")}
          >Сохранить выбор</button>
        </div>
      )}

      <h2>Индексаторы SCIP</h2>
      <div className="langs">
        {tools.tools.map((item) => (
          <div className="lang" key={item.name}>
            <strong>{item.name}</strong>
            <span className={`pill ${item.found ? "ok" : ""}`}>{item.found ? "в каталоге" : "нет"}</span>
            <p>
              {item.label}
              {item.executes_project_code ? " · запускает сборку проекта" : ""}
              {item.can_download ? (
                <button type="button" className="quiet inline" disabled={busy === `fetch:${item.name}`} onClick={() => fetchTool(item.name)}>
                  {busy === `fetch:${item.name}` ? "Скачиваем…" : "Скачать"}
                </button>
              ) : null}
            </p>
          </div>
        ))}
      </div>

      {changed ? (
        <div className="actions">
          <span className="hint">Изменения применятся при следующем чтении каталога.</span>
          <button type="button" className="quiet" onClick={() => { setChanged(false); onReindex(); }}>Перечитать каталог</button>
        </div>
      ) : null}
    </div>
  );
}
