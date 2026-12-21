import { useState, type FormEvent } from "react";
import type { GitlabConnected } from "./contracts";
import { isApiError } from "./contracts";

type Api = (path: string, options?: RequestInit) => Promise<any>;

/** Подключение репозитория GitLab как проекта. Токен уходит на сервер и в окне больше не показывается. */
export default function GitlabConnect({ api, notify, onConnected }: {
  api: Api;
  notify: (text: string, ok?: boolean) => void;
  onConnected: (id: string) => void;
}) {
  const [url, setUrl] = useState("");
  const [branch, setBranch] = useState("main");
  const [name, setName] = useState("");
  const [token, setToken] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  async function submit(event: FormEvent) {
    event.preventDefault();
    if (!url.trim()) {
      setError("Впишите адрес репозитория.");
      return;
    }
    setBusy(true);
    setError("");
    try {
      const body: GitlabConnected | { error: string } = await api("/api/gitlab/projects", {
        method: "POST",
        body: JSON.stringify({
          url: url.trim(),
          branch: branch.trim() || undefined,
          name: name.trim() || undefined,
          token: token.trim() || undefined,
        }),
      });
      if (isApiError(body)) {
        setError(body.error);
        return;
      }
      setToken("");
      setUrl("");
      setName("");
      notify("Репозиторий подключён, каталог читается. Файлы на диске не меняются.");
      onConnected(body.id);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  }

  return (
    <form onSubmit={submit} className="open gitlab">
      <p className="lead">Сервер получит копию ветки и прочитает её. Токен нужен только для закрытых репозиториев: достаточно права на чтение.</p>
      <label>Адрес репозитория<input value={url} onChange={(event) => setUrl(event.target.value)} placeholder="https://gitlab.example.com/группа/проект.git" /></label>
      <label>Ветка<input value={branch} onChange={(event) => setBranch(event.target.value)} placeholder="main" /></label>
      <label>Имя в списке<input value={name} onChange={(event) => setName(event.target.value)} placeholder="Как в адресе, если пусто" /></label>
      <label>Токен на чтение<input type="password" autoComplete="off" value={token} onChange={(event) => setToken(event.target.value)} placeholder="Пусто для открытого репозитория" /></label>
      {error ? <p className="field-error">{error}</p> : null}
      <div className="actions">
        <button type="submit" className="quiet" disabled={busy}>{busy ? "Подключаем…" : "Подключить репозиторий"}</button>
      </div>
    </form>
  );
}
