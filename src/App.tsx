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
import { SessionTabs } from "./components/SessionTabs";
import { Sidebar, type NavPage } from "./components/Sidebar";
import { ToastStack, type ToastData, type ToastKind } from "./components/Toast";
import { HomePage } from "./pages/HomePage";
import { AddressBookPage } from "./pages/AddressBookPage";
import { SettingsPage } from "./pages/SettingsPage";
import { ViewerPage } from "./pages/ViewerPage";
import { api, errorText } from "./lib/api";
import { addRecent } from "./lib/recent";
import {
  type AddressBookEntry,
  type AddressEntryDraft,
  type AppConfig,
  type ApprovalWaiting,
  type AuthMode,
  type ConnectInfo,
  type ConnectionRequest,
  type HostStatus,
  type LocalInfo,
  type Monitor,
  type PresetId,
  type SavedDevice,
  type ViewerClosed,
  isMobilePlatform,
} from "./lib/types";

interface ReconnectTarget {
  target: string;
  address: string;
  mode: AuthMode;
  password: string;
  preset: PresetId;
}

interface SessionTab {
  info: ConnectInfo;
  reconnect?: ReconnectTarget;
  reconnecting?: boolean;
  /** Viewer-side mode that stops all mouse and keyboard input. */
  viewOnly?: boolean;
}

export default function App() {
  const [page, setPage] = useState<NavPage>("home");
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [local, setLocal] = useState<LocalInfo | null>(null);
  const [monitors, setMonitors] = useState<Monitor[]>([]);
  const [savedDevices, setSavedDevices] = useState<SavedDevice[]>([]);
  const [addressBook, setAddressBook] = useState<AddressBookEntry[]>([]);
  const [pendingTarget, setPendingTarget] = useState<string | null>(null);
  const [status, setStatus] = useState<HostStatus | null>(null);
  const [sessions, setSessions] = useState<SessionTab[]>([]);
  const [activeViewerId, setActiveViewerId] = useState<number | null>(null);
  const [approvalWaiting, setApprovalWaiting] = useState<ApprovalWaiting | null>(
    null,
  );
  const [incomingRequest, setIncomingRequest] =
    useState<ConnectionRequest | null>(null);
  const [connectError, setConnectError] = useState<string | null>(null);
  const [toasts, setToasts] = useState<ToastData[]>([]);
  const [bootError, setBootError] = useState<string | null>(null);
  const [booted, setBooted] = useState(false);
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

  // Deliberately unadvertised: Ctrl+Shift+M (while the app is focused and
  // not typing in a field) reopens the master-password dialog in change
  // mode. There is no menu item or button for it anywhere.
  useEffect(() => {
    if (!local || isMobilePlatform(local.platform)) return;
    const handler = (event: KeyboardEvent) => {
      if (event.repeat || !event.ctrlKey || !event.shiftKey || event.altKey || event.metaKey) {
        return;
      }
      if (event.key.toLowerCase() !== "m") return;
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
  // master-password setup): offer to replace the generated host password
  // with a deliberate master password, once per launch until answered.
  useEffect(() => {
    if (masterPwPrompted.current) return;
    if (!config || config.masterPasswordSet) return;
    if (!local || isMobilePlatform(local.platform)) return;
    masterPwPrompted.current = true;
    setMasterPwMode("setup");
    setMasterPwOpen(true);
  }, [config, local]);

  const submitMasterPassword = async (password: string) => {
    await api.setPassword(password);
    const fresh = await api.getConfig();
    const result = await api.saveConfig({ ...fresh, masterPasswordSet: true });
    setConfig(result.config);
    setMasterPwOpen(false);
    notify(
      masterPwMode === "change"
        ? "Master password changed. Use the new password for future connections."
        : "Master password set. Use it to connect to this computer without an approval prompt.",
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

  const notify = useCallback((message: string, kind: ToastKind = "info") => {
    const id = ++toastSeq.current;
    setToasts((current) => [...current.slice(-2), { id, message, kind }]);
    window.setTimeout(() => {
      setToasts((current) => current.filter((toast) => toast.id !== id));
    }, 4800);
  }, []);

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
          const next = await api.connectPeer(
            reconnect.target,
            reconnect.address,
            reconnect.mode,
            reconnect.password,
            reconnect.preset,
          );
          if (token.cancelled) {
            void api.disconnectPeer(next.viewerId).catch(() => undefined);
            return;
          }
          reconnectTokens.current.delete(oldViewerId);
          setSessions((current) =>
            current.map((item) =>
              item.info.viewerId === oldViewerId
                ? { ...item, info: next, reconnect, reconnecting: false }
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
        .startHost(config.monitorIndex, config.allowInput)
        .then((next) => setStatus(next))
        .catch((error) => notify(errorText(error), "error"));
    }
  }, [booted, config, notify, status]);

  const startHost = useCallback(async () => {
    if (!config) return false;
    try {
      const next = await api.startHost(config.monitorIndex, config.allowInput);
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

  const toggleAllowInput = useCallback(
    async (enabled: boolean) => {
      try {
        const next = await api.setHostInputEnabled(enabled);
        setConfig(next);
        setStatus((current) => (current ? { ...current, allowInput: enabled } : current));
        notify(
          enabled ? "Remote input enabled" : "Remote input disabled — viewers are view-only",
          "info",
        );
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [notify],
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

  const connect = useCallback(
    async (
      target: string,
      password: string,
      preset: PresetId,
      address: string,
      mode: AuthMode,
    ) => {
      setApprovalWaiting(null);
      setConnectError(null);
      try {
        const info = await api.connectPeer(
          target,
          address,
          mode,
          password,
          preset,
        );
        // Connecting to this same machine (a loopback test) stays out of the
        // pickers and the address book.
        if (!config || info.hostId !== config.id) {
          addRecent(target, info.hostname || target, info.hostId);
          void api
            .touchAddressEntry(target, info.hostname || target, info.hostId)
            .then(setAddressBook)
            .catch(() => undefined);
        }
        setApprovalWaiting(null);
        const reconnect: ReconnectTarget = {
          target,
          address,
          mode,
          password,
          preset,
        };
        setSessions((current) => [
          ...current.filter((session) => session.info.viewerId !== info.viewerId),
          { info, reconnect },
        ]);
        setActiveViewerId(info.viewerId);
        notify(`Connected to ${info.hostname}`, "success");
        return info;
      } catch (error) {
        const message = errorText(error);
        setApprovalWaiting(null);
        setConnectError(message);
        notify(message, "error");
        return null;
      }
    },
    [notify, config?.id],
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

  const rememberSessionPassword = useCallback(
    (viewerId: number, password: string) => {
      setSessions((current) =>
        current.map((session) =>
          session.info.viewerId === viewerId && session.reconnect
            ? {
                ...session,
                reconnect: { ...session.reconnect, password },
              }
            : session,
        ),
      );
    },
    [],
  );

  const loadSavedPassword = useCallback(async (hostId: string) => {
    try {
      return await api.getSavedPassword(hostId);
    } catch (error) {
      notify(errorText(error), "error");
      return null;
    }
  }, [notify]);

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

  const connectFromAddressBook = useCallback((entry: AddressBookEntry) => {
    setActiveViewerId(null);
    setPendingTarget(entry.target);
    setPage("home");
  }, []);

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

  // View-only is a property of the tab, so it survives React re-renders and a
  // reconnect after a brief outage.
  const setSessionViewOnly = useCallback((viewerId: number, viewOnly: boolean) => {
    setSessions((current) =>
      current.map((session) =>
        session.info.viewerId === viewerId ? { ...session, viewOnly } : session,
      ),
    );
  }, []);

  // Keep a valid active tab when the current one is closed.
  useEffect(() => {
    if (activeViewerId === null) return;
    if (sessions.some((session) => session.info.viewerId === activeViewerId)) return;
    setActiveViewerId(
      sessions.length > 0 ? sessions[sessions.length - 1].info.viewerId : null,
    );
  }, [sessions, activeViewerId]);

  const activeSession =
    sessions.find((session) => session.info.viewerId === activeViewerId) ?? null;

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
    <div className="app-shell">
      <Sidebar
        page={activeSession ? null : page}
        running={status.running}
        connected={status.connected}
        peer={status.peer}
        relay={status.relay}
        relayConfigured={!!config.relayUrl}
        version={local?.version || "0.3.1"}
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
        onSoon={(feature) => notify(`${feature} is not part of this MVP yet.`, "info")}
      />
      <div className="workspace">
        {sessions.length > 0 && (
          <SessionTabs
            sessions={sessions.map((session) => ({
              viewerId: session.info.viewerId,
              hostname: session.info.hostname,
              peerAddr: session.info.peerAddr,
            }))}
            activeViewerId={activeViewerId}
            onSelect={setActiveViewerId}
            onClose={closeSession}
            onNew={() => {
              setActiveViewerId(null);
              setPage("home");
            }}
          />
        )}
        <main className={`main-area ${activeSession ? "viewer-active" : ""}`}>
          <div className={`page-pane ${activeSession ? "is-hidden" : ""}`}>
            {page === "home" ? (
              <HomePage
                config={config}
                status={status}
                local={local}
                monitors={monitors}
                serviceMode={local?.serviceMode ?? false}
                onStartHost={startHost}
                onStopHost={stopHost}
                onToggleAllowInput={toggleAllowInput}
                onMonitorChange={changeMonitor}
                onConnect={connect}
                connectError={connectError}
                onDismissConnectError={() => setConnectError(null)}
                approvalWaiting={approvalWaiting}
                savedDevices={savedDevices}
                onLoadSavedPassword={loadSavedPassword}
                onSavePassword={saveDevicePassword}
                onRememberSessionPassword={rememberSessionPassword}
                onChangePassword={changePassword}
                onRegeneratePassword={regeneratePassword}
                onOpenSettings={() => setPage("settings")}
                onApplyRelay={applyRelaySettings}
                pendingTarget={pendingTarget}
                onPendingTargetUsed={() => setPendingTarget(null)}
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
                  viewOnly={session.viewOnly ?? false}
                  onViewOnlyChange={(viewOnly) =>
                    setSessionViewOnly(session.info.viewerId, viewOnly)
                  }
                  onClose={() => closeSession(session.info.viewerId)}
                />
              </div>
            );
          })}
        </main>
      </div>
      <ToastStack
        toasts={toasts}
        onDismiss={(id) =>
          setToasts((current) => current.filter((toast) => toast.id !== id))
        }
      />
      {incomingRequestPrompt}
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
