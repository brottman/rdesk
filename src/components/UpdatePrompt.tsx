import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { api } from "../lib/api";
import { formatAppVersion, type UpdateCheck } from "../lib/types";

/** Wait a moment after startup so the window paints first. */
const CHECK_DELAY_MS = 2500;

/**
 * Asks GitHub whether a newer release exists and offers to download and run the
 * installer. Stays silent when GitHub cannot be reached - an offline machine
 * must never see an error dialog on startup.
 */
export function UpdatePrompt() {
  const [update, setUpdate] = useState<UpdateCheck | null>(null);
  const [hidden, setHidden] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Service-managed installs apply updates as SYSTEM (no UAC). Fetched here
  // because this component mounts outside the app's config state.
  const [serviceManaged, setServiceManaged] = useState(false);
  const [autoUpdate, setAutoUpdate] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void Promise.allSettled([api.getLocalInfo(), api.getConfig()]).then(
      ([localResult, configResult]) => {
        if (cancelled) return;
        if (localResult.status === "fulfilled") {
          setServiceManaged(localResult.value.serviceMode);
        }
        if (configResult.status === "fulfilled") {
          setAutoUpdate(configResult.value.autoUpdate);
        }
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  const runCheck = useCallback(() => {
    return api
      .checkForUpdate()
      .then((result) => {
        if (result.available) {
          setUpdate(result);
          setHidden(false);
        }
      })
      .catch(() => {
        // Offline, or GitHub is not reachable from here.
      });
  }, []);
  const runCheckRef = useRef(runCheck);
  runCheckRef.current = runCheck;

  useEffect(() => {
    // On Android and iOS the backend reports no update (those builds come from
    // the platform's store), so this stays silent there by itself.
    let cancelled = false;
    const timer = window.setTimeout(() => {
      if (!cancelled) void runCheckRef.current();
    }, CHECK_DELAY_MS);

    // The tray menu's "Check for updates" re-runs the same check on demand.
    let unlisten: (() => void) | undefined;
    listen("tray-check-updates", () => void runCheckRef.current())
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => undefined);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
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
          {serviceManaged && autoUpdate
            ? " It will be applied automatically when no session is active — or install now."
            : ""}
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
    background: "rgba(8, 12, 18, 0.55)",
    fontFamily: "system-ui, -apple-system, 'Segoe UI', sans-serif",
  },
  card: {
    width: "min(420px, calc(100vw - 48px))",
    padding: "22px 24px 20px",
    borderRadius: 12,
    background: "#1f2530",
    color: "#e8edf4",
    boxShadow: "0 24px 60px rgba(0, 0, 0, 0.45)",
    border: "1px solid rgba(255, 255, 255, 0.08)",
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
    color: "#c3ccd9",
  },
  notes: {
    margin: "0 0 8px",
    fontSize: 13,
    lineHeight: 1.5,
    color: "#9aa7b8",
    whiteSpace: "pre-wrap",
  },
  error: {
    margin: "8px 0 0",
    fontSize: 12,
    lineHeight: 1.5,
    color: "#ff9a8b",
  },
  hint: {
    margin: "12px 0 0",
    fontSize: 12,
    color: "#8d9aab",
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
    color: "#c3ccd9",
    border: "1px solid rgba(255, 255, 255, 0.18)",
  },
} as const;
