import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  KeyRound,
  Loader2,
  RefreshCw,
  UserCheck,
} from "lucide-react";
import { ConfirmDialog } from "./components/ConfirmDialog";
import { Logo } from "./components/Logo";
import { Sidebar, type NavPage } from "./components/Sidebar";
import { ToastStack, type ToastData, type ToastKind } from "./components/Toast";
import { HomePage } from "./pages/HomePage";
import { SettingsPage } from "./pages/SettingsPage";
import { ViewerPage } from "./pages/ViewerPage";
import { api, errorText } from "./lib/api";
import { addRecent } from "./lib/recent";
import {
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
} from "./lib/types";

interface PendingSave {
  hostId: string;
  label: string;
  target: string;
  password: string;
}

export default function App() {
  const [page, setPage] = useState<NavPage>("home");
  const [config, setConfig] = useState<AppConfig | null>(null);
  const [local, setLocal] = useState<LocalInfo | null>(null);
  const [monitors, setMonitors] = useState<Monitor[]>([]);
  const [savedDevices, setSavedDevices] = useState<SavedDevice[]>([]);
  const [status, setStatus] = useState<HostStatus | null>(null);
  const [viewer, setViewer] = useState<ConnectInfo | null>(null);
  const [viewerEnded, setViewerEnded] = useState<string | null>(null);
  const [pendingSave, setPendingSave] = useState<PendingSave | null>(null);
  const [sessionReady, setSessionReady] = useState(false);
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
  const viewerRef = useRef<ConnectInfo | null>(null);
  const autoStartTried = useRef(false);
  const promptedHosts = useRef<Set<string>>(new Set());

  viewerRef.current = viewer;

  const notify = useCallback((message: string, kind: ToastKind = "info") => {
    const id = ++toastSeq.current;
    setToasts((current) => [...current.slice(-2), { id, message, kind }]);
    window.setTimeout(() => {
      setToasts((current) => current.filter((toast) => toast.id !== id));
    }, 4800);
  }, []);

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
    register<ViewerClosed>("viewer-closed", (payload) => {
      if (viewerRef.current) {
        setViewerEnded(payload.reason || "The remote session ended.");
      }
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

    return () => {
      disposed = true;
      cleanups.forEach((cleanup) => cleanup());
    };
  }, [notify]);

  useEffect(() => {
    let disposed = false;
    (async () => {
      try {
        const [nextConfig, nextLocal, nextMonitors, nextStatus, nextSaved] =
          await Promise.all([
            api.getConfig(),
            api.getLocalInfo(),
            api.listMonitors(),
            api.getHostStatus(),
            api.listSavedDevices(),
          ]);
        if (disposed) return;
        setConfig(nextConfig);
        setLocal(nextLocal);
        setMonitors(nextMonitors);
        setStatus(nextStatus);
        setSavedDevices(nextSaved);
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
        const next = await api.saveConfig({ ...config, monitorIndex: index });
        setConfig(next);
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
        addRecent(target, info.hostname || target, info.hostId);
        setApprovalWaiting(null);
        setPendingSave(null);
        setSessionReady(false);
        setViewerEnded(null);
        setViewer(info);
        notify(`Connected to ${info.hostname}`, "success");
        if (
          mode === "password" &&
          info.hostId &&
          !savedDevices.some((device) => device.hostId === info.hostId) &&
          !promptedHosts.current.has(info.hostId)
        ) {
          promptedHosts.current.add(info.hostId);
          setPendingSave({
            hostId: info.hostId,
            label: info.hostname || target,
            target,
            password,
          });
        }
        return true;
      } catch (error) {
        const message = errorText(error);
        setApprovalWaiting(null);
        setConnectError(message);
        notify(message, "error");
        return false;
      }
    },
    [notify, savedDevices],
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
        promptedHosts.current.delete(hostId);
        notify("Saved password removed", "info");
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [notify],
  );

  const commitPendingSave = useCallback(async () => {
    if (!pendingSave) return;
    try {
      const saved = await api.saveDevicePassword(
        pendingSave.hostId,
        pendingSave.label,
        pendingSave.target,
        pendingSave.password,
      );
      setSavedDevices(saved);
      setPendingSave(null);
      promptedHosts.current.add(pendingSave.hostId);
      notify("Password saved for this machine", "success");
    } catch (error) {
      notify(`Could not save the password: ${errorText(error)}`, "error");
    }
  }, [notify, pendingSave]);

  const closeViewer = useCallback(() => {
    void api.disconnectPeer().catch(() => undefined);
    setViewer(null);
    setViewerEnded(null);
    setSessionReady(false);
  }, []);

  const saveConfig = useCallback(
    async (next: AppConfig) => {
      try {
        const saved = await api.saveConfig(next);
        setConfig(saved);
        notify("Settings saved", "success");
        return true;
      } catch (error) {
        notify(errorText(error), "error");
        return false;
      }
    },
    [notify],
  );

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

  const savePasswordPrompt = (
    <ConfirmDialog
      open={!!pendingSave && sessionReady}
      title={pendingSave ? `Save password for ${pendingSave.label}?` : "Save password?"}
      description={
        pendingSave ? (
          <>
            Authenticated successfully with device <b>{pendingSave.hostId}</b>. Save this
            machine&apos;s password for next time? Only Windows DPAPI ciphertext is written
            to disk, and you can forget it in Settings.
          </>
        ) : null
      }
      confirmLabel="Save password"
      accent
      icon={<KeyRound size={20} />}
      onCancel={() => setPendingSave(null)}
      onConfirm={() => void commitPendingSave()}
    />
  );

  if (viewer) {
    return (
      <>
        <ViewerPage
          session={viewer}
          endedReason={viewerEnded}
          onClose={closeViewer}
          onReady={() => setSessionReady(true)}
        />
        <ToastStack
          toasts={toasts}
          onDismiss={(id) =>
            setToasts((current) => current.filter((toast) => toast.id !== id))
          }
        />
        {incomingRequestPrompt}
        {savePasswordPrompt}
      </>
    );
  }

  if (bootError) {
    return (
      <div className="boot-screen">
        <div className="boot-card">
          <div className="boot-icon error">
            <AlertTriangle size={26} />
          </div>
          <h1>Rottman Desk could not start</h1>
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
          <h1>Rottman Desk</h1>
          <p>Preparing your encrypted desktop…</p>
          <Loader2 size={22} className="spin" />
        </div>
      </div>
    );
  }

  return (
    <div className="app-shell">
      <Sidebar
        page={page}
        running={status.running}
        connected={status.connected}
        peer={status.peer}
        relay={status.relay}
        relayConfigured={!!config.relayUrl}
        version={local?.version || "0.1.0"}
        onNavigate={setPage}
        onSoon={(feature) => notify(`${feature} is not part of this MVP yet.`, "info")}
      />
      <main className="main-area">
        {page === "home" ? (
          <HomePage
            config={config}
            status={status}
            local={local}
            monitors={monitors}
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
            onChangePassword={changePassword}
            onRegeneratePassword={regeneratePassword}
            onOpenSettings={() => setPage("settings")}
            notify={notify}
          />
        ) : (
          <SettingsPage
            config={config}
            status={status}
            local={local}
            monitors={monitors}
            onSave={saveConfig}
            onRegeneratePassword={regeneratePassword}
            onRegenerateId={regenerateId}
            savedDevices={savedDevices}
            onForgetPassword={forgetSavedPassword}
            notify={notify}
          />
        )}
      </main>
      <ToastStack
        toasts={toasts}
        onDismiss={(id) =>
          setToasts((current) => current.filter((toast) => toast.id !== id))
        }
      />
      {incomingRequestPrompt}
      {savePasswordPrompt}
    </div>
  );
}
