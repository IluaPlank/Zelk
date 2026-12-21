import { useEffect, useState } from "react";
import type { AdminOperation, AdminRows, AdminTable } from "./contracts";
import { isApiError } from "./contracts";
import type { Ask } from "./Ask";

type Api = (path: string, options?: RequestInit) => Promise<any>;

const PAGE = 25;

function cell(value: unknown): string {
  if (value === null || value === undefined) return "";
  return typeof value === "object" ? JSON.stringify(value) : String(value);
}

/**
 * Просмотр служебных таблиц Zelk и несколько проверенных операций.
 * Произвольного SQL здесь нет: сервер принимает только операции из `AdminOperation`.
 */
export default function DatabasePanel({ api, notify, ask }: { api: Api; notify: (text: string, ok?: boolean) => void; ask: Ask }) {
  const [tables, setTables] = useState<AdminTable[]>([]);
  const [name, setName] = useState("workspaces");
  const [page, setPage] = useState<AdminRows | null>(null);
  const [offset, setOffset] = useState(0);

  useEffect(() => {
    api("/api/admin/pg/tables").then((body) => {
      if (body && Array.isArray(body.tables)) setTables(body.tables);
      else if (isApiError(body)) notify(body.error, false);
    }).catch((err) => notify(`Список таблиц не прочитан: ${String(err)}`, false));
  }, []);

  async function load(table = name, from = offset) {
    let body: AdminRows | { error: string };
    try {
      body = await api(`/api/admin/pg/tables/${table}?limit=${PAGE}&offset=${from}`);
    } catch (err) {
      notify(String(err), false);
      setPage(null);
      return;
    }
    if (isApiError(body)) {
      notify(body.error, false);
      setPage(null);
    } else {
      setPage(body);
    }
  }

  useEffect(() => { load(name, offset); }, [name, offset]);

  async function run(operation: AdminOperation, question: string) {
    if (!(await ask.confirm(question))) return;
    const body = await api("/api/admin/pg/apply", { method: "POST", body: JSON.stringify({ ...operation, confirmed: true }) });
    if (isApiError(body)) {
      notify(body.error, false);
      return;
    }
    notify("Готово. Операция записана в журнал.");
    load();
  }

  const current = tables.find((item) => item.name === name);
  const columns = page && page.rows.length ? Object.keys(page.rows[0]) : [];

  return (
    <div className="group">
      <p className="lead">Только служебная база Zelk. Таблицы графа открыты для чтения, изменения идут отдельными проверенными действиями.</p>
      <label>Таблица
        <select value={name} onChange={(event) => { setOffset(0); setName(event.target.value); }}>
          {tables.map((item) => (
            <option key={item.name} value={item.name}>{item.name} — {item.title} (~{item.rows_estimate})</option>
          ))}
        </select>
      </label>
      {current && current.kind === "graph" ? <p className="lead">Граф: только просмотр.</p> : null}
      {page && page.rows.length === 0 ? <p className="empty">В таблице нет строк.</p> : null}
      {page && page.rows.length > 0 ? (
        <div className="scroll">
          <table className="rows">
            <thead>
              <tr>{columns.map((column) => <th key={column}>{column}</th>)}<th /></tr>
            </thead>
            <tbody>
              {page.rows.map((row, index) => (
                <tr key={index}>
                  {columns.map((column) => <td key={column} title={cell(row[column])}>{cell(row[column])}</td>)}
                  <td className="row-actions">
                    {name === "mcp_access_tokens" && !row.revoked_at ? (
                      <button type="button" className="quiet danger" onClick={() => run({ op: "token_revoke", token_id: Number(row.id) }, "Отозвать токен? Агенты с ним потеряют доступ.")}>Отозвать</button>
                    ) : null}
                    {name === "workspaces" ? (
                      <button type="button" className="quiet" onClick={async () => {
                        const next = await ask.prompt("Новое имя проекта", String(row.display_name || ""));
                        if (next && next.trim()) run({ op: "project_rename", workspace: String(row.workspace_uid), name: next.trim() }, `Переименовать проект в «${next.trim()}»?`);
                      }}>Переименовать</button>
                    ) : null}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      ) : null}
      <div className="row-actions">
        <button type="button" className="quiet" disabled={offset === 0} onClick={() => setOffset(Math.max(0, offset - PAGE))}>Назад</button>
        <button type="button" className="quiet" disabled={!page || page.rows.length < PAGE} onClick={() => setOffset(offset + PAGE)}>Дальше</button>
      </div>
    </div>
  );
}
