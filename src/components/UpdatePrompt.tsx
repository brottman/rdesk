import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../lib/api";
import { formatAppVersion, type UpdateCheck } from "../lib/types";

/**
 * Manual update prompt. Nothing checks for updates on launch; the tray's
 * "Check for updates" action asks GitHub on demand and offers the installer.
 */
export function UpdatePrompt() {
  const [update, setUpdate] = useState<UpdateCheck | null>(null);
  const [hidden, setHidden] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Service-managed installs apply updates as SYSTEM (no UAC). Fetched here
  // because this component mounts outside the app's config state.
  const [serviceManaged, setServiceManaged] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void api
      .getLocalInfo()
      .then((local) => {
        if (!cancelled) setServiceManaged(local.serviceMode);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  const runCheck = useCallback(() => {
    return api
      .checkForUpdate()
      .then((result) => {
        if (!result.available) return;
        setUpdate(result);
        setHidden(false);
      })
      .catch(() => {
        // Offline, or GitHub is not reachable from here.
      });
  }, []);
  const runCheckRef = useRef(runCheck);
  runCheckRef.current = runCheck;

  useEffect(() => {
    // Only the tray menu's explicit "Check for updates" triggers this prompt.
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    listen("tray-check-updates", () => void runCheckRef.current())
      .then((fn) => {
        if (cancelled) fn();
        else unlisten = fn;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const install = useCallback(async () => {
    if (!update) return;
    setBusy(true);
    setError(null);
    if (serviceManaged) {
      try {
        // The service downloads and applies as SYSTEM: no elevation prompt.
        // It acknowledges once the update cycle is triggered; the installer
        // then replaces this process and relaunches it.
        await api.installUpdateNow();
        return;
      } catch {
        // Fall through to the direct download + elevated installer below.
      }
    }
    try {
      await api.installUpdate(update);
    } catch (reason) {
      setBusy(false);
      setError(typeof reason === "string" ? reason : String(reason));
    }
  }, [update, serviceManaged]);

  if (!update || hidden) return null;

  return (
    <div style={styles.backdrop} role="dialog" aria-modal="true" aria-label="Update available">
      <div style={styles.card}>
        <h2 style={styles.title}>Update available</h2>
        <p style={styles.body}>
          You are running {formatAppVersion(update.currentVersion)}.{" "}
          {formatAppVersion(update.latestVersion)} is ready.
        </p>
        {update.notes ? <p style={styles.notes}>{update.notes}</p> : null}
        {error ? <p style={styles.error}>{error}</p> : null}
        <div style={styles.actions}>
          <button
            type="button"
            style={styles.secondary}
            onClick={() => setHidden(true)}
            disabled={busy}
          >
            Later
          </button>
          <button type="button" style={styles.primary} onClick={install} disabled={busy}>
            {busy ? "Updating..." : "Install now"}
          </button>
        </div>
        {busy ? <p style={styles.hint}>The update installs silently; the app reopens when it is done.</p> : null}
      </div>
    </div>
  );
}

const styles = {
  backdrop: {
    position: "fixed",
    inset: 0,
    zIndex: 10000,
    display: "flex",
    alignItems: "center",
    justifyContent: "center",
    background: "var(--scrim)",
    fontFamily: "system-ui, -apple-system, 'Segoe UI', sans-serif",
  },
  card: {
    width: "min(420px, calc(100vw - 48px))",
    padding: "22px 24px 20px",
    borderRadius: 12,
    background: "var(--card-top)",
    color: "var(--text)",
    boxShadow: "var(--shadow)",
    border: "1px solid var(--border)",
  },
  title: {
    margin: "0 0 10px",
    fontSize: 17,
    fontWeight: 600,
  },
  body: {
    margin: "0 0 8px",
    fontSize: 13,
    lineHeight: 1.5,
    color: "var(--text-soft)",
  },
  notes: {
    margin: "0 0 8px",
    fontSize: 13,
    lineHeight: 1.5,
    color: "var(--muted)",
    whiteSpace: "pre-wrap",
  },
  error: {
    margin: "8px 0 0",
    fontSize: 12,
    lineHeight: 1.5,
    color: "var(--red-text)",
  },
  hint: {
    margin: "12px 0 0",
    fontSize: 12,
    color: "var(--muted-2)",
  },
  actions: {
    display: "flex",
    justifyContent: "flex-end",
    gap: 10,
    marginTop: 18,
  },
  primary: {
    padding: "8px 16px",
    fontSize: 13,
    fontWeight: 600,
    borderRadius: 8,
    border: "none",
    cursor: "pointer",
    background: "#3d8bfd",
    color: "#ffffff",
  },
  secondary: {
    padding: "8px 16px",
    fontSize: 13,
    borderRadius: 8,
    cursor: "pointer",
    background: "transparent",
    color: "var(--text-soft)",
    border: "1px solid var(--border)",
  },
} as const;
