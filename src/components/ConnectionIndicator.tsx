import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Logo } from "./Logo";
import { api } from "../lib/api";
import type { ConnectionIndicatorState } from "../lib/types";

/** Compact always-on-top host notification for an active remote session. */
export function ConnectionIndicator() {
  const [state, setState] = useState<ConnectionIndicatorState>({
    visible: true,
    peer: null,
    allowInput: true,
  });

  useEffect(() => {
    let disposed = false;
    void api
      .getConnectionIndicator()
      .then((next) => {
        if (!disposed) setState(next);
      })
      .catch(() => undefined);
    const unlisten = listen<ConnectionIndicatorState>(
      "connection-indicator",
      (event) => {
        if (!disposed) setState(event.payload);
      },
    );
    return () => {
      disposed = true;
      void unlisten.then((stop) => stop()).catch(() => undefined);
    };
  }, []);

  if (!state.visible) return null;

  return (
    <div className="connection-indicator" role="status" aria-live="polite">
      <div className="connection-indicator-mark">
        <Logo size={30} />
        <span className="connection-indicator-dot" aria-hidden="true" />
      </div>
      <div className="connection-indicator-copy">
        <strong>Remote control active</strong>
        <span>
          {state.peer
            ? `${state.peer} · ${state.allowInput ? "Full control" : "View only"}`
            : state.allowInput
              ? "A remote viewer is connected with full control"
              : "A remote viewer is connected in view-only mode"}
        </span>
      </div>
      <span className="connection-indicator-brand">rDesk</span>
    </div>
  );
}
