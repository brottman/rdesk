import { useEffect, useRef, useState } from "react";
import { Check, Loader2, Server, X } from "lucide-react";
import { api, errorText } from "../lib/api";

/**
 * Relay setup in one screen: server + secret, one Connect button. A
 * successful connect verifies both against the relay, applies the settings
 * immediately (no separate Save step), and only reports success once the
 * relay actually shows this device registered.
 */
export function RelaySetupDialog({
  open,
  initialUrl,
  initialSecret,
  onClose,
  onApply,
}: {
  open: boolean;
  initialUrl: string;
  initialSecret: string;
  onClose: () => void;
  /** Persist the relay settings now (no separate Settings save). Throws on failure. */
  onApply: (url: string, secret: string) => Promise<void>;
}) {
  const [serverUrl, setServerUrl] = useState(initialUrl);
  const [secret, setSecret] = useState(initialSecret);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const [removed, setRemoved] = useState(false);
  const secretRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (!open) return;
    setServerUrl(initialUrl);
    setSecret(initialSecret);
    setError(null);
    setDone(false);
    setRemoved(false);
    setBusy(false);
  }, [open, initialUrl, initialSecret]);

  if (!open) return null;

  const urlProblem = (value: string): string | null => {
    const trimmed = value.trim();
    if (!trimmed) return "Enter the relay server address.";
    const scheme = trimmed.match(/^([a-zA-Z][\w+.-]*):\/\//);
    if (scheme && !["ws", "wss", "http", "https"].includes(scheme[1].toLowerCase())) {
      return "The relay server must use ws:// or wss://.";
    }
    if (/[?#\s]/.test(trimmed)) {
      return "The relay server address cannot contain spaces, a query, or a fragment.";
    }
    return null;
  };

  // A 401/403 from the relay still proves the server was reached; the
  // backend maps those to this wording (relay.rs dial()).
  const reachedButUnauthorized = (message: string) =>
    /rejected the connection|401|403/i.test(message);

  const sleep = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

  async function applyAndConfirm(url: string, appliedSecret: string) {
    await onApply(url, appliedSecret);
    if (url === "") {
      setRemoved(true);
      setDone(true);
      return;
    }
    // Saving is not the finish line: wait until the relay reports this
    // device online so "connected" means registered, not just stored.
    for (let attempt = 0; attempt < 12; attempt += 1) {
      await sleep(700);
      try {
        const presence = await api.testRelay(url, appliedSecret, false);
        if (presence.online) {
          setDone(true);
          return;
        }
      } catch {
        // Registration may still be in flight; keep polling.
      }
    }
    throw new Error(
      "Settings saved, but this device has not registered with the relay yet. " +
        "Wait a few seconds, then press Connect again — or watch the relay status in Settings.",
    );
  }

  async function connect() {
    const url = serverUrl.trim();
    const problem = urlProblem(url);
    if (problem) {
      setError(problem);
      return;
    }
    const entered = secret.trim();
    setBusy(true);
    setError(null);
    try {
      await api.testRelay(url, entered, false);
      if (entered.length < 16) {
        // Answered without a secret (e.g. an anonymous relay). Our relay
        // requires one before settings can be applied.
        setError(
          "Connection successful — the server responded. Now enter the relay secret and press Connect again.",
        );
        secretRef.current?.focus();
        return;
      }
      await applyAndConfirm(url, entered);
    } catch (failure) {
      const message = errorText(failure);
      if (reachedButUnauthorized(message)) {
        setError(
          entered.length >= 16
            ? message
            : "Connection successful — the server responded. Now enter the relay secret and press Connect again.",
        );
        if (entered.length < 16) secretRef.current?.focus();
      } else {
        setError(message);
      }
    } finally {
      setBusy(false);
    }
  }

  async function removeRelay() {
    setBusy(true);
    setError(null);
    try {
      await applyAndConfirm("", "");
    } catch (failure) {
      setError(errorText(failure));
    } finally {
      setBusy(false);
    }
  }

  const title = done ? "Relay" : initialUrl ? "Change relay" : "Set up relay";

  return (
    <div className="modal-backdrop" onMouseDown={busy ? undefined : onClose}>
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="relay-setup-title"
        onMouseDown={(event) => event.stopPropagation()}
      >
        <div className="modal-head">
          <div className="modal-icon accent">
            <Server size={20} />
          </div>
          <div>
            <h2 id="relay-setup-title">{title}</h2>
            <div className="modal-copy">
              {done
                ? removed
                  ? "The relay has been removed. This device is LAN-only now."
                  : "Connection successful — this device is registered with the relay."
                : "Enter your relay server and secret, then press Connect. Settings are applied immediately on success — no separate Save step."}
            </div>
          </div>
          <button
            type="button"
            className="icon-button ghost"
            onClick={onClose}
            disabled={busy}
            aria-label="Close"
          >
            <X size={17} />
          </button>
        </div>

        <div className="modal-body">
          {!done && (
            <>
              <label className="field-label" htmlFor="relay-setup-server">
                Relay server
              </label>
              <input
                id="relay-setup-server"
                type="text"
                value={serverUrl}
                autoFocus
                spellCheck={false}
                placeholder="wss://relay.example.com"
                style={{ width: "100%", marginTop: 6 }}
                disabled={busy}
                onChange={(event) => {
                  setServerUrl(event.target.value);
                  setError(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !busy) void connect();
                }}
              />
              <label
                className="field-label"
                htmlFor="relay-setup-secret"
                style={{ display: "block", marginTop: 12 }}
              >
                Relay secret
              </label>
              <input
                id="relay-setup-secret"
                ref={secretRef}
                type="password"
                value={secret}
                spellCheck={false}
                placeholder="Paste the relay's RELAY_SECRET"
                style={{ width: "100%", marginTop: 6 }}
                disabled={busy}
                onChange={(event) => {
                  setSecret(event.target.value);
                  setError(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !busy) void connect();
                }}
              />
            </>
          )}

          {done && (
            <p style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <Check size={15} /> {removed ? "Relay removed." : "Relay is set up."}
            </p>
          )}

          {error && (
            <p style={{ color: "var(--red)", marginTop: 10 }} role="alert">
              {error}
            </p>
          )}
        </div>

        <div className="modal-actions">
          {initialUrl && !done && (
            <button
              type="button"
              className="text-button"
              disabled={busy}
              onClick={() => void removeRelay()}
              style={{ marginRight: "auto" }}
            >
              Remove relay
            </button>
          )}
          {!done && (
            <button type="button" className="button secondary" onClick={onClose} disabled={busy}>
              Cancel
            </button>
          )}
          {!done && (
            <button
              type="button"
              className="button primary"
              disabled={busy || !serverUrl.trim()}
              onClick={() => void connect()}
            >
              {busy ? <Loader2 size={15} className="spin" /> : null}
              {busy ? "Connecting…" : "Connect"}
            </button>
          )}
          {done && (
            <button type="button" className="button primary" onClick={onClose}>
              Done
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
