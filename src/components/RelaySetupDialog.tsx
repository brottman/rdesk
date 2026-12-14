import { useEffect, useState } from "react";
import { Check, Loader2, Server, X } from "lucide-react";
import { api, errorText } from "../lib/api";

type Step = "server" | "password" | "done";

/**
 * Relay setup wizard: server address first, then the secret, applied
 * immediately on success. There is deliberately no separate Save step —
 * a successful connection test *is* the save, so the relay starts working
 * as soon as this dialog completes.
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
  const [step, setStep] = useState<Step>("server");
  const [serverUrl, setServerUrl] = useState(initialUrl);
  const [secret, setSecret] = useState(initialSecret);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [removed, setRemoved] = useState(false);

  useEffect(() => {
    if (!open) return;
    setStep("server");
    setServerUrl(initialUrl);
    setSecret(initialSecret);
    setError(null);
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

  async function probe(candidateUrl: string, candidateSecret: string) {
    return api
      .testRelay(candidateUrl, candidateSecret, false)
      .then((result) => ({ ok: true as const, online: result.online }))
      .catch((failure) => ({ ok: false as const, error: errorText(failure) }));
  }

  // A 401/403 from the relay still proves the server was reached; the
  // backend maps those to this wording (relay.rs dial()).
  const reachedButUnauthorized = (message: string) =>
    /rejected the connection|401|403/i.test(message);

  async function apply(url: string, appliedSecret: string) {
    setBusy(true);
    setError(null);
    try {
      await onApply(url, appliedSecret);
      setRemoved(url === "");
      setStep("done");
    } catch (failure) {
      setError(errorText(failure));
    } finally {
      setBusy(false);
    }
  }

  async function connectFromServerStep() {
    const url = serverUrl.trim();
    const problem = urlProblem(url);
    if (problem) {
      setError(problem);
      return;
    }
    const candidate = secret.trim();
    setBusy(true);
    setError(null);
    const result = await probe(url, candidate);
    setBusy(false);
    if (result.ok && candidate.length >= 16) {
      await apply(url, candidate);
      return;
    }
    if (result.ok || reachedButUnauthorized(result.ok ? "" : result.error)) {
      // The server answered. Next it needs its secret.
      setStep("password");
      return;
    }
    setError(result.ok ? "Could not connect to the relay server." : result.error);
  }

  async function connectFromPasswordStep() {
    const entered = secret.trim();
    if (entered.length < 16) {
      setError("The relay secret must be at least 16 characters.");
      return;
    }
    const url = serverUrl.trim();
    setBusy(true);
    setError(null);
    const result = await probe(url, entered);
    setBusy(false);
    if (!result.ok) {
      setError(result.error);
      return;
    }
    await apply(url, entered);
  }

  const title = step === "done" ? "Relay" : initialUrl ? "Change relay" : "Set up relay";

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
              {step === "server" &&
                "Enter your relay server. It lets your 9-digit ID work over the internet without a port forward."}
              {step === "password" &&
                "Connection successful — the server responded. Now enter its relay secret (RELAY_SECRET)."}
              {step === "done" &&
                (removed
                  ? "The relay has been removed. This device is LAN-only now."
                  : "Connection successful — relay settings are saved and applied. This device will show as connected in a few seconds.")}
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
          {step === "server" && (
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
                onChange={(event) => {
                  setServerUrl(event.target.value);
                  setError(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !busy) void connectFromServerStep();
                }}
              />
              <p className="settings-hint" style={{ marginTop: 8 }}>
                A plain hostname also works, e.g. relay.example.com
              </p>
            </>
          )}

          {step === "password" && (
            <>
              <p style={{ display: "flex", alignItems: "center", gap: 6 }}>
                <Check size={15} /> Server reached: <code>{serverUrl.trim()}</code>
              </p>
              <label className="field-label" htmlFor="relay-setup-secret" style={{ marginTop: 10, display: "block" }}>
                Relay secret
              </label>
              <input
                id="relay-setup-secret"
                type="password"
                value={secret}
                autoFocus
                spellCheck={false}
                placeholder="Paste the relay's RELAY_SECRET"
                style={{ width: "100%", marginTop: 6 }}
                onChange={(event) => {
                  setSecret(event.target.value);
                  setError(null);
                }}
                onKeyDown={(event) => {
                  if (event.key === "Enter" && !busy) void connectFromPasswordStep();
                }}
              />
            </>
          )}

          {step === "done" && (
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
          {initialUrl && step !== "done" && (
            <button
              type="button"
              className="text-button"
              disabled={busy}
              onClick={() => void apply("", "")}
              style={{ marginRight: "auto" }}
            >
              Remove relay
            </button>
          )}
          {step === "password" && (
            <button
              type="button"
              className="button secondary"
              disabled={busy}
              onClick={() => {
                setStep("server");
                setError(null);
              }}
            >
              Back
            </button>
          )}
          {step !== "done" && (
            <button type="button" className="button secondary" onClick={onClose} disabled={busy}>
              Cancel
            </button>
          )}
          {step === "server" && (
            <button
              type="button"
              className="button primary"
              disabled={busy || !serverUrl.trim()}
              onClick={() => void connectFromServerStep()}
            >
              {busy ? <Loader2 size={15} className="spin" /> : null}
              {busy ? "Connecting…" : "Connect"}
            </button>
          )}
          {step === "password" && (
            <button
              type="button"
              className="button primary"
              disabled={busy || secret.trim().length < 16}
              onClick={() => void connectFromPasswordStep()}
            >
              {busy ? <Loader2 size={15} className="spin" /> : null}
              {busy ? "Connecting…" : "Connect"}
            </button>
          )}
          {step === "done" && (
            <button type="button" className="button primary" onClick={onClose}>
              Done
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
