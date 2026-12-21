import { useState } from "react";
import type { ReactNode } from "react";

type Pending = { text: string; input?: string; resolve: (answer: string | null) => void };

export interface Ask {
  confirm: (text: string) => Promise<boolean>;
  prompt: (text: string, initial?: string) => Promise<string | null>;
  dialog: ReactNode;
}

/** Подтверждение и ввод внутри окна: `window.confirm` и `window.prompt` в окне Tauri не показываются. */
export function useAsk(): Ask {
  const [pending, setPending] = useState<Pending | null>(null);
  const [value, setValue] = useState("");

  function open(text: string, input?: string): Promise<string | null> {
    return new Promise((resolve) => {
      setValue(input ?? "");
      setPending({ text, input, resolve });
    });
  }

  function close(answer: string | null) {
    pending?.resolve(answer);
    setPending(null);
  }

  const dialog = pending ? (
    <div className="ask-backdrop" onMouseDown={() => close(null)}>
      <form
        className="ask"
        role="dialog"
        aria-modal="true"
        onMouseDown={(event) => event.stopPropagation()}
        onKeyDown={(event) => { if (event.key === "Escape") close(null); }}
        onSubmit={(event) => { event.preventDefault(); close(pending.input === undefined ? "" : value); }}
      >
        <p>{pending.text}</p>
        {pending.input !== undefined ? <input autoFocus value={value} onChange={(event) => setValue(event.target.value)} /> : null}
        <div className="ask-buttons">
          <button type="button" className="quiet" onClick={() => close(null)}>Отмена</button>
          <button type="submit" className="primary" autoFocus={pending.input === undefined}>Да</button>
        </div>
      </form>
    </div>
  ) : null;

  return {
    confirm: (text) => open(text).then((answer) => answer !== null),
    prompt: (text, initial = "") => open(text, initial),
    dialog,
  };
}
