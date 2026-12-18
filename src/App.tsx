import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  Loader2,
  RefreshCw,
  UserCheck,
} from "lucide-react";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { MasterPasswordDialog } from "./components/MasterPasswordDialog";
import { Logo } from "./components/Logo";
import {
  PendingConnectionView,
  type PendingSession,
} from "./components/PendingConnectionView";
import { SessionTabs } from "./components/SessionTabs";
import { Sidebar, type NavPage } from "./components/Sidebar";
import { ToastStack, type ToastData, type ToastKind } from "./components/Toast";
import { HomePage } from "./pages/HomePage";
import { AddressBookPage } from "./pages/AddressBookPage";
import { SettingsPage } from "./pages/SettingsPage";
import { ViewerPage } from "./pages/ViewerPage";
import { api, errorText } from "./lib/api";
import { copyText } from "./lib/clipboard";
import { addRecent } from "./lib/recent";
import { normalizeMac, readMac, rememberMac, wolKey } from "./lib/wol";
import {
  type AddressBookEntry,
  type AddressEntryDraft,
  type AppConfig,
  type ApprovalWaiting,
  type AuthMode,
  type ConnectInfo,
  type ConnectionRequest,
  type ContactInfo,
  type HostStatus,
  type LocalInfo,
  type MachineRestartRequest,
  type Monitor,
  type PresetId,
  type SavedDevice,
  type ViewerClosed,
  type WindowsUpdateRequest,
  formatId,
  isMobilePlatform,
  presetId,
} from "./lib/types";

interface ReconnectTarget {
  target: string;
  address: string;
  mode: AuthMode;
  password: string;
  preset: PresetId;
  /** Latest host-issued resume token, refreshed after every reconnect. */
  resumeToken: string;
  /** Sessionless tool mode preserved across reconnects. */
  tool?: "cli" | "files";
}

interface SessionTab {
  info: ConnectInfo;
  reconnect?: ReconnectTarget;
  reconnecting?: boolean;
  openTerminal?: boolean;
  openFiles?: boolean;
}

/** Wake-on-LAN polling interval and total wait for a sleeping host. */
const WAKE_POLL_MS = 2000;
const WAKE_TIMEOUT_MS = 60_000;

type Theme = "light" | "dark";

export default function App() {
  const [theme, setTheme] = useState<Theme>(() => {
    const stored = window.localStorage.getItem("rdesk-theme");
    return stored === "dark" ? "dark" : "light";
  });

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    window.localStorage.setItem("rdesk-theme", theme);
  }, [theme]);

  const [page, setPage] = useState<NavPage>("home");
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [local, setLocal] = useState<LocalInfo | null>(null);
  /** Latest GitHub-published release used as the reference for host versions. */
  const [latestPublishedVersion, setLatestPublishedVersion] = useState(() => {
    try {
      return window.localStorage.getItem("rdesk-latest-published") || "";
    } catch {
      return "";
    }
  });
  const [monitors, setMonitors] = useState<Monitor[]>([]);
  const [savedDevices, setSavedDevices] = useState<SavedDevice[]>([]);
  const [addressBook, setAddressBook] = useState<AddressBookEntry[]>([]);
  const [status, setStatus] = useState<HostStatus | null>(null);
  const [sessions, setSessions] = useState<SessionTab[]>([]);
  const [pendingSessions, setPendingSessions] = useState<PendingSession[]>([]);
  const [restartRequest, setRestartRequest] = useState<MachineRestartRequest | null>(
    null,
  );
  const [windowsUpdateRequest, setWindowsUpdateRequest] =
    useState<WindowsUpdateRequest | null>(null);
  const pendingSessionsRef = useRef<PendingSession[]>([]);
  const pendingSeq = useRef(0);
  const savedDevicesRef = useRef<SavedDevice[]>([]);
  savedDevicesRef.current = savedDevices;
  const configRef = useRef<AppConfig | null>(null);
  configRef.current = config;
  const [activeViewerId, setActiveViewerId] = useState<number | null>(null);
  /** App-wide input mode shared by every viewer tab, open or future. */
  const [viewOnly, setViewOnly] = useState(false);
  const viewOnlyRef = useRef(viewOnly);
  viewOnlyRef.current = viewOnly;
  /** Global hotkey-armed mode exposing one-click updates for older hosts. */
  const [remoteUpdateEnabled, setRemoteUpdateEnabled] = useState(false);
  const remoteUpdateEnabledRef = useRef(remoteUpdateEnabled);
  remoteUpdateEnabledRef.current = remoteUpdateEnabled;
  const [approvalWaiting, setApprovalWaiting] = useState<ApprovalWaiting | null>(
    null,
  );
  const [incomingRequest, setIncomingRequest] =
    useState<ConnectionRequest | null>(null);
  const [toasts, setToasts] = useState<ToastData[]>([]);
  const [bootError, setBootError] = useState<string | null>(null);
  const [booted, setBooted] = useState(false);
  const [updateAction, setUpdateAction] = useState<
    "idle" | "checking" | "installing"
  >("idle");
  const updateActionRef = useRef(updateAction);
  updateActionRef.current = updateAction;
  const toastSeq = useRef(0);
  const autoStartTried = useRef(false);
  const activeViewerIdRef = useRef<number | null>(null);
  activeViewerIdRef.current = activeViewerId;
  const sessionsRef = useRef<SessionTab[]>([]);
  sessionsRef.current = sessions;
  const reconnectTokens = useRef(new Map<number, { cancelled: boolean }>());
  const [masterPwOpen, setMasterPwOpen] = useState(false);
  const [masterPwMode, setMasterPwMode] = useState<"setup" | "change">("setup");
  const masterPwPrompted = useRef(false);

  // Deliberately unadvertised: Ctrl+Shift+Alt+M (while the app is focused
  // and not typing in a field) reopens the hidden system master-password
  // dialog in change mode. There is no menu item or button for it anywhere.
  useEffect(() => {
    if (!local || isMobilePlatform(local.platform)) return;
    const handler = (event: KeyboardEvent) => {
      if (event.repeat || !event.ctrlKey || !event.shiftKey || !event.altKey || event.metaKey) {
        return;
      }
      if (event.code !== "KeyM" && event.key.toLowerCase() !== "m") return;
      const target = event.target as HTMLElement | null;
      if (
        target &&
        (target.tagName === "INPUT" ||
          target.tagName === "TEXTAREA" ||
          target.tagName === "SELECT" ||
          target.isContentEditable)
      ) {
        return;
      }
      event.preventDefault();
      setMasterPwMode("change");
      setMasterPwOpen(true);
    };
    window.addEventListener("keydown", handler);
    return () => window.removeEventListener("keydown", handler);
  }, [local]);

  // First run (or first launch after upgrading an install that predates the
  // master-password setup): offer to set the hidden system master password
  // separately from the user-facing host password, once per launch until
  // answered.
  useEffect(() => {
    if (masterPwPrompted.current) return;
    if (!config || config.masterPasswordSet) return;
    if (!local || isMobilePlatform(local.platform)) return;
    masterPwPrompted.current = true;
    setMasterPwMode("setup");
    setMasterPwOpen(true);
  }, [config, local]);

  const submitMasterPassword = async (password: string) => {
    await api.setMasterPassword(password);
    const fresh = await api.getConfig();
    const result = await api.saveConfig({ ...fresh, masterPasswordSet: true });
    setConfig(result.config);
    setMasterPwOpen(false);
    notify(
      masterPwMode === "change"
        ? "Master password changed. The host password on Home was not changed."
        : "Master password set separately from the host password on Home.",
      "success",
    );
  };

  const skipMasterPassword = async () => {
    if (!config) throw new Error("Settings have not loaded yet.");
    const result = await api.saveConfig({ ...config, masterPasswordSet: true });
    setConfig(result.config);
    setMasterPwOpen(false);
  };

  // Keep the desktop tray menu/tooltip in sync with the same status and
  // config the UI renders. The Rust command is a no-op on mobile.
  useEffect(() => {
    if (!config) return;
    void api
      .setTrayStatus({
        running: status?.running ?? false,
        relay: status?.relay ?? false,
        relayConfigured: !!config.relayUrl.trim(),
        connected: status?.connected ?? false,
        peer: status?.peer ?? null,
        serviceMode: local?.serviceMode ?? false,
      })
      .catch(() => undefined);
  }, [config, local?.serviceMode, status]);

  // Reflect view-only mode in the native title bar and document title.
  useEffect(() => {
    const title = viewOnly ? "rDesk — View Only" : "rDesk";
    document.title = title;
    void api.setWindowTitle(title).catch(() => undefined);
  }, [viewOnly]);

  // Show the floating host notification while a full-control remote session
  // is active. Width/height require an actual capture stream, so sessionless
  // CLI/files connections do not trigger it.
  const connectionIndicatorVisible =
    !!local &&
    !isMobilePlatform(local.platform) &&
    !!status?.connected &&
    !!status?.allowInput &&
    (status?.width ?? 0) > 0 &&
    (status?.height ?? 0) > 0;
  const connectionIndicatorPeer = status?.peer ?? null;
  useEffect(() => {
    if (!local || isMobilePlatform(local.platform)) return;
    void api
      .setConnectionIndicator(
        connectionIndicatorVisible,
        connectionIndicatorPeer,
      )
      .catch(() => undefined);
  }, [
    connectionIndicatorVisible,
    connectionIndicatorPeer,
    local?.platform,
  ]);

  const notify = useCallback((message: string, kind: ToastKind = "info") => {
    const id = ++toastSeq.current;
    setToasts((current) => [...current.slice(-2), { id, message, kind }]);
    window.setTimeout(() => {
      setToasts((current) => current.filter((toast) => toast.id !== id));
    }, 4800);
  }, []);

  const rememberPublishedVersion = useCallback((version: string) => {
    if (!version) return;
    setLatestPublishedVersion(version);
    try {
      window.localStorage.setItem("rdesk-latest-published", version);
    } catch {
      // A storage failure only loses the offline fallback.
    }
  }, []);

  const refreshPublishedVersion = useCallback(async () => {
    try {
      const result = await api.checkForUpdate();
      rememberPublishedVersion(result.latestVersion);
    } catch {
      // Keep the last known release and fall back to the local build version.
    }
  }, [rememberPublishedVersion]);

  useEffect(() => {
    void refreshPublishedVersion();
  }, [refreshPublishedVersion]);

  // Sidebar update button: one click checks GitHub, then downloads and installs
  // the newest release immediately. Service-managed installs use the SYSTEM
  // service path first; direct installs use the normal signed installer flow.
  const runSidebarUpdate = useCallback(async () => {
    if (updateActionRef.current !== "idle") return;
    updateActionRef.current = "checking";
    setUpdateAction("checking");
    try {
      const result = await api.checkForUpdate();
      rememberPublishedVersion(result.latestVersion);
      if (!result.available) {
        updateActionRef.current = "idle";
        setUpdateAction("idle");
        notify("rDesk is up to date", "success");
        return;
      }
      updateActionRef.current = "installing";
      setUpdateAction("installing");
      notify(`Downloading rDesk ${result.latestVersion}…`, "info");
      if (local?.serviceMode) {
        try {
          await api.installUpdateNow();
          notify(
            "Update install started — rDesk will reopen automatically",
            "success",
          );
          return;
        } catch {
          // Fall through to the direct installer flow if the service cannot
          // start the update right now.
        }
      }
      await api.installUpdate(result);
      // Normally the app quits while the installer runs; recover the button if
      // this build returns instead.
      updateActionRef.current = "idle";
      setUpdateAction("idle");
    } catch (error) {
      updateActionRef.current = "idle";
      setUpdateAction("idle");
      notify(`Update failed: ${errorText(error)}`, "error");
    }
  }, [local?.serviceMode, notify, rememberPublishedVersion]);

  // Global shortcut: Ctrl+Shift+Alt+V toggles full control versus view-only
  // for the entire app, including before any session exists. Capture phase
  // keeps the combination away from the remote viewer stage.
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.repeat) return;
      if (!event.ctrlKey || !event.shiftKey || !event.altKey || event.metaKey) {
        return;
      }
      if (event.code !== "KeyV" && event.key.toLowerCase() !== "v") return;
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      const next = !viewOnlyRef.current;
      viewOnlyRef.current = next;
      setViewOnly(next);
      notify(
        next
          ? "View-only mode enabled for all sessions"
          : "Full control enabled for all sessions",
        next ? "info" : "success",
      );
    };
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, [notify]);

  // Global shortcut: Ctrl+Shift+Alt+R enables or disables remote update mode.
  // While enabled, Home shows the Relay tab and only that tab shows one-click
  // Update actions for older online hosts.
  useEffect(() => {
    const handler = (event: KeyboardEvent) => {
      if (event.repeat) return;
      if (!event.ctrlKey || !event.shiftKey || !event.altKey || event.metaKey) {
        return;
      }
      if (event.code !== "KeyR" && event.key.toLowerCase() !== "r") return;
      event.preventDefault();
      event.stopPropagation();
      event.stopImmediatePropagation();
      const next = !remoteUpdateEnabledRef.current;
      remoteUpdateEnabledRef.current = next;
      setRemoteUpdateEnabled(next);
      notify(
        next
          ? "Remote update mode enabled — Relay tab visible with Update buttons for older hosts"
          : "Remote update mode disabled",
        next ? "info" : "success",
      );
    };
    window.addEventListener("keydown", handler, true);
    return () => window.removeEventListener("keydown", handler, true);
  }, [notify]);

  const dropSession = useCallback((viewerId: number) => {
    setSessions((current) =>
      current.filter((session) => session.info.viewerId !== viewerId),
    );
    if (activeViewerIdRef.current === viewerId) {
      setActiveViewerId(null);
      setPage("home");
    }
  }, []);

  // A host update (or a brief network outage) ends the viewer stream. Keep the
  // tab and retry with the same credentials for about two minutes instead of
  // dropping the session immediately.
  const reconnectSession = useCallback(
    async (session: SessionTab) => {
      const oldViewerId = session.info.viewerId;
      const reconnect = session.reconnect;
      if (!reconnect || session.reconnecting) return;

      const token = { cancelled: false };
      reconnectTokens.current.set(oldViewerId, token);
      setSessions((current) =>
        current.map((item) =>
          item.info.viewerId === oldViewerId ? { ...item, reconnecting: true } : item,
        ),
      );
      notify(
        `Connection lost — reconnecting to ${
          session.info.hostname || reconnect.target
        }…`,
        "info",
      );

      const delays = [1000, 2000, 3000, 5000, 8000, 13000, 21000, 30000, 30000];
      for (const delay of delays) {
        await new Promise((resolve) => window.setTimeout(resolve, delay));
        if (token.cancelled) return;
        try {
          const next = reconnect.tool
            ? await api.connectToolPeer(
                reconnect.target,
                reconnect.address,
                reconnect.mode,
                reconnect.password,
                reconnect.preset,
                reconnect.tool,
                reconnect.resumeToken || session.info.resumeToken || undefined,
              )
            : await api.connectPeer(
                reconnect.target,
                reconnect.address,
                reconnect.mode,
                reconnect.password,
                reconnect.preset,
                reconnect.resumeToken || session.info.resumeToken || undefined,
              );
          if (token.cancelled) {
            void api.disconnectPeer(next.viewerId).catch(() => undefined);
            return;
          }
          const nextReconnect: ReconnectTarget = {
            ...reconnect,
            resumeToken: next.resumeToken || reconnect.resumeToken,
          };
          reconnectTokens.current.delete(oldViewerId);
          setSessions((current) =>
            current.map((item) =>
              item.info.viewerId === oldViewerId
                ? { ...item, info: next, reconnect: nextReconnect, reconnecting: false }
                : item,
            ),
          );
          setActiveViewerId((current) =>
            current === oldViewerId ? next.viewerId : current,
          );
          notify(`Reconnected to ${next.hostname}`, "success");
          return;
        } catch {
          // The host may still be restarting; keep trying.
        }
      }

      reconnectTokens.current.delete(oldViewerId);
      dropSession(oldViewerId);
      notify(
        `Could not reconnect to ${session.info.hostname || reconnect.target}.`,
        "error",
      );
    },
    [dropSession, notify],
  );

  useEffect(() => {
    let disposed = false;
    const cleanups: Array<() => void> = [];

    const register = <T,>(event: string, handler: (payload: T) => void) => {
      listen<T>(event, (message) => handler(message.payload))
        .then((unlisten) => {
          if (disposed) unlisten();
          else cleanups.push(unlisten);
        })
        .catch((error) => {
          console.error(`Could not register ${event}`, error);
        });
    };

    register<HostStatus>("host-status", (next) => {
      setStatus(next);
      setConfig((current) =>
        current && current.allowInput !== next.allowInput
          ? { ...current, allowInput: next.allowInput }
          : current,
      );
    });
    register<string>("host-error", (message) => notify(message, "error"));
    register<unknown>("tray-minimized", () => {
      notify("rDesk is still running in the tray. Click its icon to reopen, or Quit from the tray menu.", "info");
    });
    register<unknown>("tray-open-settings", () => setPage("settings"));
    register<ViewerClosed>("viewer-closed", (payload) => {
      const session = sessionsRef.current.find(
        (item) => item.info.viewerId === payload.viewerId,
      );
      if (!session?.reconnect || payload.reason === "Disconnected") {
        dropSession(payload.viewerId);
        return;
      }
      void reconnectSession(session);
    });
    register<ApprovalWaiting>("approval-waiting", (payload) => {
      setApprovalWaiting(payload);
    });
    register<ConnectionRequest>("connection-request", (payload) => {
      setIncomingRequest(payload);
    });
    register<string>("connection-request-closed", (requestId) => {
      setIncomingRequest((current) =>
        current && current.requestId === requestId ? null : current,
      );
    });
    // The service client reconnects after an update restarts the service, or
    // when the service starts after the app. Re-read its state so the UI
    // switches from the portable host to service mode.
    register<unknown>("service-ready", () => {
      void (async () => {
        try {
          const [nextConfig, nextLocal, nextStatus] = await Promise.all([
            api.getConfig(),
            api.getLocalInfo(),
            api.getHostStatus(),
          ]);
          setConfig(nextConfig);
          setLocal(nextLocal);
          setStatus(nextStatus);
        } catch (error) {
          console.error("Could not refresh the service state", error);
        }
      })();
    });

    return () => {
      disposed = true;
      cleanups.forEach((cleanup) => cleanup());
    };
  }, [dropSession, notify, reconnectSession]);

  useEffect(() => {
    let disposed = false;
    (async () => {
      try {
        // Load in parallel, but keep the mandatory pieces separate from the
        // optional ones: capture is desktop-only, so an unsupported platform
        // must not turn "there are no monitors" into a failed start.
        const [nextConfig, nextLocal, nextStatus, nextSaved, nextAddress] =
          await Promise.all([
            api.getConfig(),
            api.getLocalInfo(),
            api.getHostStatus(),
            api.listSavedDevices(),
            api.listAddressBook(),
          ]);
        const nextMonitors = await api.listMonitors().catch(() => []);
        if (disposed) return;
        setConfig(nextConfig);
        setLocal(nextLocal);
        setMonitors(nextMonitors);
        setStatus(nextStatus);
        setSavedDevices(nextSaved);
        setAddressBook(nextAddress);
        setBooted(true);
      } catch (error) {
        if (!disposed) setBootError(errorText(error));
      }
    })();
    return () => {
      disposed = true;
    };
  }, []);

  useEffect(() => {
    if (!config || !status || !booted || autoStartTried.current) return;
    autoStartTried.current = true;
    if (config.autoStart && !status.running) {
      void api
        .startHost(config.monitorIndex)
        .then((next) => setStatus(next))
        .catch((error) => notify(errorText(error), "error"));
    }
  }, [booted, config, notify, status]);

  const startHost = useCallback(async () => {
    if (!config) return false;
    try {
      const next = await api.startHost(config.monitorIndex);
      setStatus(next);
      setConfig((current) => (current ? { ...current, autoStart: true } : current));
      notify("Remote control is ready for connections", "success");
      return true;
    } catch (error) {
      notify(errorText(error), "error");
      return false;
    }
  }, [config, notify]);

  const stopHost = useCallback(async () => {
    try {
      await api.stopHost();
      setStatus((current) =>
        current
          ? {
              ...current,
              running: false,
              connected: false,
              peer: null,
              fps: 0,
              kbps: 0,
            }
          : current,
      );
      setConfig((current) => (current ? { ...current, autoStart: false } : current));
      notify("Remote control stopped", "info");
      return true;
    } catch (error) {
      notify(errorText(error), "error");
      return false;
    }
  }, [notify]);

  const toggleAllowMultipleViewers = useCallback(
    async (enabled: boolean) => {
      if (!config) return false;
      try {
        const result = await api.saveConfig({
          ...config,
          allowMultipleViewers: enabled,
        });
        setConfig(result.config);
        notify(
          enabled
            ? "Multiple viewers enabled — extra viewers join view-only"
            : "Multiple viewers disabled",
          "info",
        );
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [config, notify],
  );

  const changeMonitor = useCallback(
    async (index: number) => {
      if (!config) return false;
      try {
        const result = await api.saveConfig({ ...config, monitorIndex: index });
        setConfig(result.config);
        notify("Shared display updated", "success");
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [config, notify],
  );

  const respondToRequest = useCallback(
    async (accept: boolean) => {
      if (!incomingRequest) return;
      const request = incomingRequest;
      setIncomingRequest(null);
      try {
        await api.respondConnectionRequest(request.requestId, accept);
        notify(
          accept
            ? "Connection approved"
            : "Connection request denied",
          accept ? "success" : "info",
        );
      } catch (error) {
        notify(errorText(error), "error");
      }
    },
    [incomingRequest, notify],
  );

  const forgetSavedPassword = useCallback(
    async (hostId: string) => {
      try {
        const saved = await api.forgetDevicePassword(hostId);
        setSavedDevices(saved);
        notify("Saved password removed", "info");
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [notify],
  );

  const saveDevicePassword = useCallback(
    async (hostId: string, label: string, target: string, password: string) => {
      try {
        const saved = await api.saveDevicePassword(hostId, label, target, password);
        setSavedDevices(saved);
        notify("Password saved for this machine", "success");
        return true;
      } catch (error) {
        notify(`Could not save the password: ${errorText(error)}`, "error");
        return false;
      }
    },
    [notify],
  );

  const patchPending = useCallback(
    (
      id: number,
      patch:
        | Partial<PendingSession>
        | ((pending: PendingSession) => Partial<PendingSession>),
    ) => {
      const next = pendingSessionsRef.current.map((pending) =>
        pending.id === id
          ? {
              ...pending,
              ...(typeof patch === "function" ? patch(pending) : patch),
            }
          : pending,
      );
      pendingSessionsRef.current = next;
      setPendingSessions(next);
    },
    [],
  );

  const removePending = useCallback((id: number) => {
    const next = pendingSessionsRef.current.filter((pending) => pending.id !== id);
    pendingSessionsRef.current = next;
    setPendingSessions(next);
  }, []);

  const startPendingConnect = useCallback(
    async (id: number, password: string, mode: AuthMode, fromSaved: boolean) => {
      const pending = pendingSessionsRef.current.find((item) => item.id === id);
      if (!pending) return;
      patchPending(id, {
        password,
        mode,
        phase: "connecting",
        error: null,
        saved: fromSaved,
      });
      setApprovalWaiting(null);
      try {
        const info = pending.tool
          ? await api.connectToolPeer(
              pending.target,
              pending.address || pending.target,
              mode,
              password,
              pending.preset,
              pending.tool,
            )
          : await api.connectPeer(
              pending.target,
              pending.address || pending.target,
              mode,
              password,
              pending.preset,
            );
        const latest = pendingSessionsRef.current.find((item) => item.id === id);
        if (!latest) {
          // The tab was closed while the connection was completing.
          void api.disconnectPeer(info.viewerId).catch(() => undefined);
          return;
        }
        removePending(id);
        if (!configRef.current || info.hostId !== configRef.current.id) {
          addRecent(pending.target, info.hostname || pending.target, info.hostId);
          void api
            .touchAddressEntry(
              pending.target,
              info.hostname || pending.target,
              info.hostId,
            )
            .then(setAddressBook)
            .catch(() => undefined);
        }
        const finalPassword = latest.password;
        const reconnect: ReconnectTarget = {
          target: pending.target,
          address: pending.address || pending.target,
          mode: latest.mode,
          password: finalPassword,
          preset: pending.preset,
          resumeToken: info.resumeToken,
          tool: latest.tool,
        };
        setApprovalWaiting(null);
        setSessions((current) => [
          ...current.filter((session) => session.info.viewerId !== info.viewerId),
          {
            info,
            reconnect,
            openTerminal: latest.openTerminal,
            openFiles: latest.openFiles,
          },
        ]);
        setActiveViewerId(info.viewerId);
        notify(`Connected to ${info.hostname}`, "success");
        if (latest.remember && finalPassword && !latest.saved) {
          void saveDevicePassword(
            info.hostId || pending.target,
            info.hostname || pending.target,
            pending.target,
            finalPassword,
          );
        }
      } catch (error) {
        if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
        const message = errorText(error);
        setApprovalWaiting(null);
        patchPending(id, { phase: "error", error: message });
        notify(message, "error");
      }
    },
    [notify, patchPending, removePending, saveDevicePassword],
  );

  const continueAfterContact = useCallback(
    async (id: number, found: ContactInfo) => {
      const pending = pendingSessionsRef.current.find((item) => item.id === id);
      if (!pending) return;
      const hostId = found.hostId || pending.hostId;
      if (found.mac) {
        rememberMac(wolKey(hostId, pending.target), found.mac);
      }
      patchPending(id, {
        hostname: found.hostname || pending.hostname || pending.target,
        hostId,
        address: found.address || "",
        mac: found.mac || pending.mac,
      });
      const savedDevice = savedDevicesRef.current.find(
        (device) =>
          (hostId && device.hostId === hostId) || device.target === pending.target,
      );
      let initialPassword = "";
      if (savedDevice) {
        try {
          initialPassword = (await api.getSavedPassword(savedDevice.hostId)) || "";
        } catch {
          // A read failure just means asking for the password.
        }
      }
      if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
      if (initialPassword) {
        notify("Saved password loaded", "success");
        await startPendingConnect(id, initialPassword, "password", true);
      } else {
        patchPending(id, { phase: "password" });
      }
    },
    [notify, patchPending, startPendingConnect],
  );

  const runPendingContact = useCallback(
    async (id: number) => {
      const pending = pendingSessionsRef.current.find((item) => item.id === id);
      if (!pending) return;
      patchPending(id, { phase: "contacting", error: null });
      try {
        const found = await api.contactPeer(pending.target);
        if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
        await continueAfterContact(id, found);
      } catch (error) {
        if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
        patchPending(id, { phase: "error", error: errorText(error) });
        if (
          !pending.mac &&
          !pending.target.trim().toLowerCase().startsWith("relay:")
        ) {
          void api
            .lookupMac(pending.target)
            .then((mac) => {
              const latest = pendingSessionsRef.current.find(
                (item) => item.id === id,
              );
              if (!latest || latest.phase !== "error" || latest.mac || !mac) {
                return;
              }
              rememberMac(wolKey(latest.hostId, latest.target), mac);
              patchPending(id, { mac });
            })
            .catch(() => undefined);
        }
      }
    },
    [continueAfterContact, patchPending],
  );

  const wakeAndRetry = useCallback(
    async (id: number, macInput: string) => {
      const pending = pendingSessionsRef.current.find((item) => item.id === id);
      if (!pending) return;
      const mac = normalizeMac(macInput);
      if (!mac) {
        patchPending(id, {
          error: "Enter a MAC address like AA:BB:CC:DD:EE:FF.",
        });
        return;
      }
      patchPending(id, { mac, phase: "waking", error: null });
      try {
        await api.wakeOnLan(mac);
      } catch (error) {
        if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
        const message = errorText(error);
        patchPending(id, { phase: "error", error: message });
        notify(message, "error");
        return;
      }
      const sent = pendingSessionsRef.current.find((item) => item.id === id);
      if (!sent) return;
      rememberMac(wolKey(sent.hostId, sent.target), mac);
      notify("Wake packet sent — waiting for the host", "info");
      const deadline = Date.now() + WAKE_TIMEOUT_MS;
      let lastError = "";
      while (Date.now() < deadline) {
        const current = pendingSessionsRef.current.find((item) => item.id === id);
        if (!current) return;
        try {
          const found = await api.contactPeer(current.target);
          if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
          await continueAfterContact(id, found);
          return;
        } catch (error) {
          lastError = errorText(error);
        }
        if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
        const remaining = deadline - Date.now();
        if (remaining <= 0) break;
        await new Promise((resolve) =>
          window.setTimeout(resolve, Math.min(WAKE_POLL_MS, remaining)),
        );
      }
      if (!pendingSessionsRef.current.some((item) => item.id === id)) return;
      const message = lastError
        ? `The host still did not answer after the wake packet (${lastError}). Check that Wake-on-LAN is enabled in its BIOS and network adapter.`
        : "The host still did not answer after the wake packet. Check that Wake-on-LAN is enabled in its BIOS and network adapter.";
      patchPending(id, { phase: "error", error: message });
      notify("Host did not wake in time", "error");
    },
    [continueAfterContact, notify, patchPending],
  );

  const openConnection = useCallback(
    (request: {
      target: string;
      hostname?: string;
      hostId?: string;
      version?: string;
      preset?: PresetId;
      openTerminal?: boolean;
      openFiles?: boolean;
      tool?: "cli" | "files";
    }) => {
      const id = --pendingSeq.current;
      const pending: PendingSession = {
        id,
        target: request.target,
        hostname: request.hostname || "",
        hostId: request.hostId || "",
        version: request.version || "",
        address: "",
        preset: request.preset || presetId(configRef.current?.viewerPreset || "balanced"),
        password: "",
        remember: true,
        mode: "password",
        phase: "contacting",
        error: null,
        mac: readMac(wolKey(request.hostId || "", request.target)),
        saved: false,
        openTerminal: request.openTerminal,
        openFiles: request.openFiles,
        tool: request.tool,
      };
      pendingSessionsRef.current = [...pendingSessionsRef.current, pending];
      setPendingSessions(pendingSessionsRef.current);
      setActiveViewerId(id);
      void runPendingContact(id);
    },
    [runPendingContact],
  );

  const sendPendingProof = useCallback(
    async (id: number, password: string) => {
      patchPending(id, { password });
      try {
        await api.sendPasswordProof(password);
      } catch (error) {
        const message = errorText(error);
        patchPending(id, { error: message });
        notify(message, "error");
      }
    },
    [notify, patchPending],
  );

  const cancelPending = useCallback(
    (id: number) => {
      removePending(id);
      setApprovalWaiting(null);
    },
    [removePending],
  );

  const saveAddressEntry = useCallback(
    async (draft: AddressEntryDraft) => {
      try {
        setAddressBook(await api.saveAddressEntry(draft));
        notify("Address book updated", "success");
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [notify],
  );

  const deleteAddressEntry = useCallback(
    async (id: string) => {
      try {
        setAddressBook(await api.deleteAddressEntry(id));
        notify("Removed from the address book", "info");
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [notify],
  );

  const connectFromAddressBook = useCallback(
    (entry: AddressBookEntry) => {
      openConnection({
        target: entry.target,
        hostname: entry.label,
        hostId: entry.hostId || undefined,
      });
    },
    [openConnection],
  );

  const openRestartDialog = useCallback((request: MachineRestartRequest) => {
    setRestartRequest(request);
  }, []);

  const openWindowsUpdateDialog = useCallback(
    (request: WindowsUpdateRequest) => {
      setWindowsUpdateRequest(request);
    },
    [],
  );

  const windowsUpdateFromTab = useCallback((viewerId: number) => {
    const session = sessionsRef.current.find(
      (item) => item.info.viewerId === viewerId,
    );
    if (session) {
      const target =
        session.reconnect?.target ||
        session.info.hostId ||
        session.info.peerAddr;
      setWindowsUpdateRequest({
        target,
        hostname: session.info.hostname || target,
        hostId: session.info.hostId,
        password: session.reconnect?.password || undefined,
      });
      return;
    }
    const pending = pendingSessionsRef.current.find(
      (item) => item.id === viewerId,
    );
    if (pending) {
      setWindowsUpdateRequest({
        target: pending.target,
        hostname: pending.hostname || pending.target,
        hostId: pending.hostId,
        password: pending.password || undefined,
      });
    }
  }, []);

  const terminalFromTab = useCallback(
    (viewerId: number) => {
      const session = sessionsRef.current.find(
        (item) => item.info.viewerId === viewerId,
      );
      if (session) {
        setActiveViewerId(viewerId);
        window.setTimeout(() => {
          window.dispatchEvent(
            new CustomEvent("rdesk-open-terminal", {
              detail: { viewerId: session.info.viewerId },
            }),
          );
        }, 50);
        return;
      }
      const pending = pendingSessionsRef.current.find((item) => item.id === viewerId);
      if (pending) {
        if (pending.tool) patchPending(pending.id, { tool: "cli" });
        else patchPending(pending.id, { openTerminal: true });
        notify("The remote CLI will open when the connection is ready.", "info");
      }
    },
    [notify, patchPending],
  );

  const filesFromTab = useCallback(
    (viewerId: number) => {
      const session = sessionsRef.current.find(
        (item) => item.info.viewerId === viewerId,
      );
      if (session) {
        setActiveViewerId(viewerId);
        window.setTimeout(() => {
          window.dispatchEvent(
            new CustomEvent("rdesk-open-files", {
              detail: { viewerId: session.info.viewerId },
            }),
          );
        }, 50);
        return;
      }
      const pending = pendingSessionsRef.current.find((item) => item.id === viewerId);
      if (pending) {
        if (pending.tool) patchPending(pending.id, { tool: "files" });
        else patchPending(pending.id, { openFiles: true });
        notify("Remote files will open when the connection is ready.", "info");
      }
    },
    [notify, patchPending],
  );

  const restartFromTab = useCallback((viewerId: number) => {
    const session = sessionsRef.current.find(
      (item) => item.info.viewerId === viewerId,
    );
    if (session) {
      const target =
        session.reconnect?.target || session.info.hostId || session.info.peerAddr;
      setRestartRequest({
        target,
        hostname: session.info.hostname || target,
        hostId: session.info.hostId,
        password: session.reconnect?.password || undefined,
      });
      return;
    }
    const pending = pendingSessionsRef.current.find((item) => item.id === viewerId);
    if (pending) {
      setRestartRequest({
        target: pending.target,
        hostname: pending.hostname || pending.target,
        hostId: pending.hostId,
        password: pending.password || undefined,
      });
    }
  }, []);

  const tabHostId = useCallback((viewerId: number) => {
    const session = sessionsRef.current.find(
      (item) => item.info.viewerId === viewerId,
    );
    if (session) return session.info.hostId || "";
    const pending = pendingSessionsRef.current.find((item) => item.id === viewerId);
    return pending?.hostId || "";
  }, []);

  const copyIdFromTab = useCallback(
    async (viewerId: number) => {
      const hostId = tabHostId(viewerId);
      if (!hostId) {
        notify("No device ID is known for this host yet.", "info");
        return;
      }
      if (await copyText(formatId(hostId))) {
        notify("Device ID copied", "success");
      } else {
        notify("Could not copy the device ID", "error");
      }
    },
    [notify, tabHostId],
  );

  const forgetPasswordFromTab = useCallback(
    async (viewerId: number) => {
      const hostId = tabHostId(viewerId);
      if (!hostId) {
        notify("No saved password is available for this host.", "info");
        return;
      }
      await forgetSavedPassword(hostId);
    },
    [forgetSavedPassword, notify, tabHostId],
  );

  const updateHostFromTab = useCallback(
    async (viewerId: number) => {
      const session = sessionsRef.current.find(
        (item) => item.info.viewerId === viewerId,
      );
      const pending = pendingSessionsRef.current.find(
        (item) => item.id === viewerId,
      );
      const target = session
        ? session.reconnect?.target ||
          session.info.hostId ||
          session.info.peerAddr
        : pending?.target || "";
      if (!target) {
        notify("No address is known for this host yet.", "info");
        return;
      }
      const hostId = session?.info.hostId || pending?.hostId || "";
      const label =
        session?.info.hostname || pending?.hostname || (hostId ? formatId(hostId) : target);
      notify(`Requesting immediate update for ${label}…`, "info");
      try {
        let password =
          session?.reconnect?.password || pending?.password || "";
        if (!password && hostId) {
          password = (await api.getSavedPassword(hostId).catch(() => null)) || "";
        }
        const message = await api.requestRemoteUpdate(target, password);
        notify(message || `Update started on ${label}`, "success");
      } catch (error) {
        notify(`Remote update failed for ${label}: ${errorText(error)}`, "error");
      }
    },
    [notify],
  );

  const performWindowsUpdate = useCallback(
    async (request: WindowsUpdateRequest) => {
      let password = request.password || "";
      if (!password && request.hostId) {
        try {
          password = (await api.getSavedPassword(request.hostId)) || "";
        } catch {
          // Without a saved password the host falls back to its approval flow.
        }
      }
      const label = request.hostname || request.target;
      notify(`Requesting Windows updates on ${label}…`, "info");
      try {
        const message = await api.requestRemoteWindowsUpdate(
          request.target,
          password,
        );
        notify(
          message || `Windows Update started on ${label}`,
          "success",
        );
      } catch (error) {
        notify(
          `Windows Update failed on ${label}: ${errorText(error)}`,
          "error",
        );
      }
    },
    [notify],
  );

  const performMachineRestart = useCallback(
    async (request: MachineRestartRequest) => {
      let password = request.password || "";
      if (!password && request.hostId) {
        try {
          password = (await api.getSavedPassword(request.hostId)) || "";
        } catch {
          // Without a saved password the host falls back to its approval flow.
        }
      }
      const label = request.hostname || request.target;
      notify(`Requesting restart of ${label}…`, "info");
      try {
        const message = await api.requestRemoteRestart(request.target, password);
        notify(message || `Restart started on ${label}`, "success");
      } catch (error) {
        notify(`Could not restart ${label}: ${errorText(error)}`, "error");
      }
    },
    [notify],
  );


  const closeSession = useCallback(
    (viewerId: number) => {
      const token = reconnectTokens.current.get(viewerId);
      if (token) {
        token.cancelled = true;
        reconnectTokens.current.delete(viewerId);
      }
      void api.disconnectPeer(viewerId).catch(() => undefined);
      dropSession(viewerId);
    },
    [dropSession],
  );

  // Keep a valid active tab when the current one is closed.
  useEffect(() => {
    if (activeViewerId === null) return;
    if (sessions.some((session) => session.info.viewerId === activeViewerId)) return;
    if (pendingSessions.some((pending) => pending.id === activeViewerId)) return;
    const lastSession = sessions[sessions.length - 1];
    const lastPending = pendingSessions[pendingSessions.length - 1];
    setActiveViewerId(
      lastSession?.info.viewerId ?? lastPending?.id ?? null,
    );
  }, [sessions, pendingSessions, activeViewerId]);

  const activeSession =
    sessions.find((session) => session.info.viewerId === activeViewerId) ?? null;
  const activePending =
    pendingSessions.find((pending) => pending.id === activeViewerId) ?? null;
  const viewerActive = !!activeSession || !!activePending;

  useEffect(() => {
    if (remoteUpdateEnabled) void refreshPublishedVersion();
  }, [refreshPublishedVersion, remoteUpdateEnabled]);

  const comparisonVersion = latestPublishedVersion || local?.version || "";

  const saveConfig = useCallback(
    async (next: AppConfig) => {
      try {
        const result = await api.saveConfig(next);
        setConfig(result.config);
        notify(
          result.restartRequired
            ? "Settings saved — restart the Windows service to apply them"
            : "Settings saved",
          result.restartRequired ? "info" : "success",
        );
        return result;
      } catch (error) {
        notify(errorText(error), "error");
        return null;
      }
    },
    [notify],
  );

  // Relay setup applies immediately (no separate Settings save): persist
  // just the relay fields onto the current config and adopt the result.
  // Throws if the host service did not keep the relay settings.
  const applyRelaySettings = async (url: string, secret: string) => {
    if (!config) throw new Error("Settings have not loaded yet.");
    const result = await api.saveConfig({ ...config, relayUrl: url, relaySecret: secret });
    setConfig(result.config);
    if (url.trim() && !result.config.relayUrl.trim()) {
      throw new Error(
        "The host service did not keep the relay settings. Make sure the Windows service is connected, then try again.",
      );
    }
    if (!url.trim() && result.config.relayUrl.trim()) {
      throw new Error("The relay settings could not be removed. Try again.");
    }
  };

  const restartService = useCallback(async () => {
    try {
      await api.restartService();
      notify("Restarting the rDesk Windows service…", "info");
      return true;
    } catch (error) {
      notify(errorText(error), "error");
      return false;
    }
  }, [notify]);

  const changePassword = useCallback(
    async (password: string) => {
      try {
        const next = await api.setPassword(password);
        setConfig(next);
        notify("Password updated", "success");
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [notify],
  );

  const regeneratePassword = useCallback(async () => {
    try {
      const next = await api.regeneratePassword();
      setConfig(next);
      notify("A new password was generated", "success");
      return true;
    } catch (error) {
      notify(errorText(error), "error");
      return false;
    }
  }, [notify]);

  const regenerateId = useCallback(async () => {
    try {
      const next = await api.regenerateId();
      setConfig(next);
      notify("A new device ID was generated", "success");
      return true;
    } catch (error) {
      notify(errorText(error), "error");
      return false;
    }
  }, [notify]);

  const incomingRequestPrompt = (
    <ConfirmDialog
      open={!!incomingRequest}
      title={
        incomingRequest
          ? `Accept connection from ${incomingRequest.name}?`
          : "Accept connection?"
      }
      description={
        incomingRequest ? (
          <>
            A viewer at <b>{incomingRequest.peer}</b> wants to control this device.
            Compare the verification code <b>{incomingRequest.code}</b> with the code
            shown on the viewer. Accept only if you expect this connection.
          </>
        ) : null
      }
      confirmLabel="Accept"
      cancelLabel="Deny"
      accent
      icon={<UserCheck size={20} />}
      onCancel={() => void respondToRequest(false)}
      onConfirm={() => void respondToRequest(true)}
    />
  );

  if (bootError) {
    return (
      <div className="boot-screen">
        <div className="boot-card">
          <div className="boot-icon error">
            <AlertTriangle size={26} />
          </div>
          <h1>rDesk could not start</h1>
          <p>{bootError}</p>
          <button className="button primary" onClick={() => window.location.reload()}>
            <RefreshCw size={16} /> Try again
          </button>
        </div>
      </div>
    );
  }

  if (!booted || !config || !status) {
    return (
      <div className="boot-screen">
        <div className="boot-brand">
          <Logo size={64} />
          <h1>rDesk</h1>
          <p>Preparing your encrypted desktop…</p>
          <Loader2 size={22} className="spin" />
        </div>
      </div>
    );
  }

  return (
    <div className={`app-shell ${viewOnly ? "view-only-mode" : ""}`}>
      <Sidebar
        page={viewerActive ? null : page}
        running={status.running}
        connected={status.connected}
        peer={status.peer}
        relay={status.relay}
        relayConfigured={!!config.relayUrl}
        version={local?.version || "0.3.1"}
        updateStatus={updateAction}
        onUpdate={() => void runSidebarUpdate()}
        onNavigate={(next) => {
          setActiveViewerId(null);
          setPage(next);
        }}
        onFiles={() => {
          const session =
            sessions.find((item) => item.info.viewerId === activeViewerId) ??
            sessions[0];
          if (!session) {
            notify("Connect to a device before transferring files.", "info");
            return;
          }
          setActiveViewerId(session.info.viewerId);
          window.setTimeout(() => {
            window.dispatchEvent(
              new CustomEvent("rdesk-open-files", {
                detail: { viewerId: session.info.viewerId },
              }),
            );
          }, 50);
        }}
      />
      <div className="workspace">
        {(sessions.length > 0 || pendingSessions.length > 0) && (
          <SessionTabs
            sessions={[
              ...sessions.map((session) => ({
                viewerId: session.info.viewerId,
                hostname: session.info.hostname,
                peerAddr: session.info.peerAddr,
                hostId: session.info.hostId,
              })),
              ...pendingSessions.map((pending) => ({
                viewerId: pending.id,
                hostname: pending.hostname || pending.target,
                peerAddr: pending.address || pending.target,
                hostId: pending.hostId,
              })),
            ]}
            activeViewerId={activeViewerId}
            onSelect={setActiveViewerId}
            onClose={(id) => {
              if (id < 0) cancelPending(id);
              else closeSession(id);
            }}
            onRestart={restartFromTab}
            onTerminal={terminalFromTab}
            onFiles={filesFromTab}
            onCopyId={(id) => void copyIdFromTab(id)}
            onForgetPassword={(id) => void forgetPasswordFromTab(id)}
            onUpdateHost={(id) => void updateHostFromTab(id)}
            onWindowsUpdate={windowsUpdateFromTab}
            savedHostIds={savedDevices.map((device) => device.hostId)}
            onNew={() => {
              setActiveViewerId(null);
              setPage("home");
            }}
          />
        )}
        <main className={`main-area ${viewerActive ? "viewer-active" : ""}`}>
          <div className={`page-pane ${viewerActive ? "is-hidden" : ""}`}>
            {page === "home" ? (
              <HomePage
                config={config}
                status={status}
                local={local}
                monitors={monitors}
                serviceMode={local?.serviceMode ?? false}
                viewerVersion={comparisonVersion}
                remoteUpdateEnabled={remoteUpdateEnabled}
                addressBook={addressBook}
                onStartHost={startHost}
                onStopHost={stopHost}
                onToggleAllowMultipleViewers={toggleAllowMultipleViewers}
                onMonitorChange={changeMonitor}
                onOpenConnection={openConnection}
                onRestartMachine={openRestartDialog}
                onWindowsUpdate={openWindowsUpdateDialog}
                onForgetPassword={forgetSavedPassword}
                savedDevices={savedDevices}
                onChangePassword={changePassword}
                onRegeneratePassword={regeneratePassword}
                onOpenSettings={() => setPage("settings")}
                onApplyRelay={applyRelaySettings}
                notify={notify}
              />
            ) : page === "address" ? (
              <AddressBookPage
                entries={addressBook}
                savedDevices={savedDevices}
                onConnect={connectFromAddressBook}
                onSave={saveAddressEntry}
                onDelete={deleteAddressEntry}
                onSavePassword={saveDevicePassword}
                onForgetPassword={forgetSavedPassword}
              />
            ) : (
              <SettingsPage
                config={config}
                status={status}
                local={local}
                monitors={monitors}
                serviceMode={local?.serviceMode ?? false}
                onSave={saveConfig}
                onApplyRelay={applyRelaySettings}
                onRestartService={restartService}
                onRegeneratePassword={regeneratePassword}
                onRegenerateId={regenerateId}
                savedDevices={savedDevices}
                onForgetPassword={forgetSavedPassword}
                theme={theme}
                onThemeChange={setTheme}
                notify={notify}
              />
            )}
          </div>
          {sessions.map((session) => {
            const isActive = session.info.viewerId === activeViewerId;
            return (
              <div
                key={session.info.viewerId}
                className={`viewer-pane ${isActive ? "is-active" : ""}`}
              >
                <ViewerPage
                  session={session.info}
                  active={isActive}
                  reconnecting={session.reconnecting}
                  viewOnly={viewOnly}
                  autoOpenTerminal={!!session.openTerminal}
                  autoOpenFiles={!!session.openFiles}
                  mobile={isMobilePlatform(local?.platform)}
                  viewerVersion={comparisonVersion}
                  onViewOnlyChange={setViewOnly}
                  onClose={() => closeSession(session.info.viewerId)}
                />
              </div>
            );
          })}
          {pendingSessions.map((pending) => (
            <div
              key={pending.id}
              className={`viewer-pane ${pending.id === activeViewerId ? "is-active" : ""}`}
            >
              <PendingConnectionView
                pending={pending}
                approvalWaiting={approvalWaiting}
                viewerVersion={comparisonVersion}
                onChangePassword={(password) =>
                  patchPending(pending.id, { password, error: null })
                }
                onToggleRemember={(remember) =>
                  patchPending(pending.id, { remember })
                }
                onChangeMac={(mac) => patchPending(pending.id, { mac })}
                onWake={(mac) => void wakeAndRetry(pending.id, mac)}
                onConnect={(password, mode) =>
                  void startPendingConnect(pending.id, password, mode, false)
                }
                onSendProof={(password) =>
                  void sendPendingProof(pending.id, password)
                }
                onRetryContact={() => void runPendingContact(pending.id)}
                onClose={() => cancelPending(pending.id)}
              />
            </div>
          ))}
        </main>
      </div>
      <ToastStack
        toasts={toasts}
        onDismiss={(id) =>
          setToasts((current) => current.filter((toast) => toast.id !== id))
        }
      />
      {incomingRequestPrompt}
      <ConfirmDialog
        open={!!windowsUpdateRequest}
        title={`Install Windows updates on ${
          windowsUpdateRequest?.hostname || "the host"
        }?`}
        description={
          <>
            This asks the host's installed rDesk Windows service to scan,
            download, and install available Windows updates as SYSTEM. It can
            take several minutes and may restart{" "}
            <strong>
              {windowsUpdateRequest?.hostname || windowsUpdateRequest?.target}
            </strong>
            , ending active sessions.
          </>
        }
        confirmLabel="Install updates"
        danger
        onCancel={() => setWindowsUpdateRequest(null)}
        onConfirm={() => {
          const request = windowsUpdateRequest;
          setWindowsUpdateRequest(null);
          if (request) void performWindowsUpdate(request);
        }}
      />
      <ConfirmDialog
        open={!!restartRequest}
        title={`Restart ${restartRequest?.hostname || "machine"}?`}
        description={
          <>
            This will immediately restart{" "}
            <strong>{restartRequest?.hostname || restartRequest?.target}</strong>.
            Any open apps on that machine will close, and its remote session will
            disconnect.
          </>
        }
        confirmLabel="Restart machine"
        danger
        onCancel={() => setRestartRequest(null)}
        onConfirm={() => {
          const request = restartRequest;
          setRestartRequest(null);
          if (request) void performMachineRestart(request);
        }}
      />
      <MasterPasswordDialog
        open={masterPwOpen}
        mode={masterPwMode}
        onSubmit={submitMasterPassword}
        onSkip={
          masterPwMode === "change"
            ? async () => setMasterPwOpen(false)
            : skipMasterPassword
        }
      />
    </div>
  );
}
