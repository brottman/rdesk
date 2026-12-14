import { useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  Eye,
  EyeOff,
  Hash,
  KeyRound,
  Loader2,
  LockKeyhole,
  Monitor,
  MousePointer2,
  Pencil,
  Play,
  RefreshCw,
  ShieldCheck,
  Square,
} from "lucide-react";
import { CopyButton } from "../components/CopyButton";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { RelaySetupDialog } from "../components/RelaySetupDialog";
import { Switch } from "../components/Switch";
import { api, errorText } from "../lib/api";
import { readRecent, relativeTime, type RecentSession } from "../lib/recent";
import {
  PRESETS,
  formatAppVersion,
  formatId,
  isMobilePlatform,
  presetId,
  type AppConfig,
  type HostStatus,
  type LocalInfo,
  type Monitor as MonitorInfo,
  type ApprovalWaiting,
  type AuthMode,
  type ConnectInfo,
  type ContactInfo,
  type Peer,
  type PresetId,
  type RelayDevice,
  type SavedDevice,
} from "../lib/types";
import type { ToastKind } from "../components/Toast";

/** Capture and input injection are desktop-only, so the host card is too. */
function hostingSupported(local: LocalInfo | null): boolean {
  return !isMobilePlatform(local?.platform);
}

interface HomePageProps {
  config: AppConfig;
  status: HostStatus | null;
  local: LocalInfo | null;
  monitors: MonitorInfo[];
  serviceMode: boolean;
  onStartHost: () => Promise<boolean>;
  onStopHost: () => Promise<boolean>;
  onToggleAllowInput: (enabled: boolean) => Promise<boolean>;
  onMonitorChange: (index: number) => Promise<boolean>;
  onConnect: (
    target: string,
    password: string,
    preset: PresetId,
    address: string,
    mode: AuthMode,
  ) => Promise<ConnectInfo | null>;
  connectError: string | null;
  onDismissConnectError: () => void;
  approvalWaiting: ApprovalWaiting | null;
  savedDevices: SavedDevice[];
  onLoadSavedPassword: (hostId: string) => Promise<string | null>;
  onSavePassword: (
    hostId: string,
    label: string,
    target: string,
    password: string,
  ) => Promise<boolean>;
  onRememberSessionPassword: (viewerId: number, password: string) => void;
  onChangePassword: (password: string) => Promise<boolean>;
  onRegeneratePassword: () => Promise<boolean>;
  onOpenSettings: () => void;
  onApplyRelay: (url: string, secret: string) => Promise<void>;
  pendingTarget: string | null;
  onPendingTargetUsed: () => void;
  notify: (message: string, kind?: ToastKind) => void;
}

export function HomePage({
  config,
  status,
  local,
  monitors,
  serviceMode,
  onStartHost,
  onStopHost,
  onToggleAllowInput,
  onMonitorChange,
  onConnect,
  connectError,
  onDismissConnectError,
  approvalWaiting,
  savedDevices,
  onLoadSavedPassword,
  onSavePassword,
  onRememberSessionPassword,
  onChangePassword,
  onRegeneratePassword,
  onOpenSettings,
  onApplyRelay,
  pendingTarget,
  onPendingTargetUsed,
  notify,
}: HomePageProps) {
  const running = !!status?.running;
  const connected = !!status?.connected;
  const [showPassword, setShowPassword] = useState(false);
  const [showConnectPassword, setShowConnectPassword] = useState(false);
  const [target, setTarget] = useState("");
  const [password, setPassword] = useState("");
  const [rememberPassword, setRememberPassword] = useState(true);
  const [preset, setPreset] = useState<PresetId>(presetId(config.viewerPreset));
  const [showRegen, setShowRegen] = useState(false);
  const [editingPassword, setEditingPassword] = useState(false);
  const [passwordDraft, setPasswordDraft] = useState("");
  const [passwordBusy, setPasswordBusy] = useState(false);
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [connectingMode, setConnectingMode] = useState<AuthMode | null>(null);
  const [relaySetupOpen, setRelaySetupOpen] = useState(false);
  const [hostBusy, setHostBusy] = useState(false);
  const [contacting, setContacting] = useState(false);
  const [connecting, setConnecting] = useState(false);
  const [contact, setContact] = useState<(ContactInfo & { inputTarget: string }) | null>(
    null,
  );
  const [formError, setFormError] = useState<string | null>(null);
  const [recent, setRecent] = useState<RecentSession[]>([]);
  const [peers, setPeers] = useState<Peer[]>([]);
  const [scanning, setScanning] = useState(false);
  const [relayDevices, setRelayDevices] = useState<RelayDevice[]>([]);
  const [relayDevicesLoading, setRelayDevicesLoading] = useState(false);
  const [relayDevicesError, setRelayDevicesError] = useState<string | null>(null);
  const [testingRelay, setTestingRelay] = useState(false);
  const [relayCheck, setRelayCheck] = useState<{ ok: boolean; text: string } | null>(
    null,
  );
  const passwordRef = useRef<HTMLInputElement>(null);
  const scanningRef = useRef(false);
  const relayDevicesRef = useRef(false);
  const connectPromise = useRef<Promise<ConnectInfo | null> | null>(null);
  const loadedFromSaved = useRef(false);
  const rememberRef = useRef(rememberPassword);
  rememberRef.current = rememberPassword;
  const contactSeq = useRef(0);
  const lastRelayCheck = useRef("");

  useEffect(() => {
    setRecent(readRecent());
    void scan();
  }, []);

  useEffect(() => {
    setPreset(presetId(config.viewerPreset));
  }, [config.viewerPreset]);

  // The relay list is a live snapshot, so refresh it while Home is open.
  useEffect(() => {
    if (!config.relayUrl.trim()) return;
    void loadRelayDevices();
    const timer = window.setInterval(() => void loadRelayDevices(), 10000);
    return () => window.clearInterval(timer);
  }, [config.relayUrl, config.relaySecret]);

  // A connection started from the address book arrives as a target. Start the
  // contact flow immediately and clear it so returning here later is blank.
  useEffect(() => {
    if (!pendingTarget) return;
    const next = pendingTarget;
    onPendingTargetUsed();
    setTarget(next);
    void startContact(next);
  }, [pendingTarget]);

  useEffect(() => {
    const url = config.relayUrl.trim();
    const secret = config.relaySecret.trim();
    if (!url || secret.length < 16) return;
    const key = `${url}\n${secret}`;
    if (lastRelayCheck.current === key) return;
    lastRelayCheck.current = key;
    void checkRelay(url, config.relaySecret);
  }, [config.relayUrl, config.relaySecret]);

  async function checkRelay(url: string, secret: string) {
    setTestingRelay(true);
    setRelayCheck(null);
    try {
      const result = await api.testRelay(url, secret);
      setRelayCheck({
        ok: true,
        text: result.online
          ? `connected · ${result.latencyMs} ms · registered`
          : `reachable · ${result.latencyMs} ms`,
      });
    } catch (failure) {
      setRelayCheck({ ok: false, text: errorText(failure) });
    } finally {
      setTestingRelay(false);
    }
  }

  const savedByHost = useMemo(
    () => new Map(savedDevices.map((device) => [device.hostId, device])),
    [savedDevices],
  );

  // A direct IP:port contact has no 9-digit ID until the host answers, so the
  // entry is also found by the address the user typed.
  const savedByTarget = useMemo(
    () => new Map(savedDevices.map((device) => [device.target, device])),
    [savedDevices],
  );

  // The relay list includes this machine; the picker is for other devices.
  const otherRelayDevices = useMemo(
    () => relayDevices.filter((device) => device.id !== config.id),
    [relayDevices, config.id],
  );

  // A self-connection is useful for testing but never belongs in the picker.
  const ownRecent = useMemo(
    () => recent.filter((item) => !config.id || item.hostId !== config.id),
    [recent, config.id],
  );

  // One Devices list instead of Recent/Nearby/Relay tabs: relay-registered
  // machines first (live status), then LAN-only peers, then recent entries
  // that are not currently reachable by either route. Deduped by host ID;
  // clicking prefers the relay entry (direct-first resolution), then LAN.
  const deviceEntries = useMemo(() => {
    type Entry = {
      key: string;
      name: string;
      detail: string;
      online: boolean;
      busy: boolean;
      saved: boolean;
      relay?: RelayDevice;
      peer?: Peer;
      recent?: RecentSession;
    };
    const byId = new Map<string, Entry>();
    for (const device of otherRelayDevices) {
      byId.set(device.id, {
        key: `id:${device.id}`,
        name: device.name || "Unnamed device",
        detail: [
          formatId(device.id),
          device.version ? formatAppVersion(device.version) : null,
          "via relay",
        ]
          .filter(Boolean)
          .join(" \u00b7 "),
        online: !device.busy,
        busy: device.busy,
        saved: savedByHost.has(device.id),
        relay: device,
      });
    }
    for (const peer of peers) {
      const existing = byId.get(peer.id);
      if (existing) {
        existing.peer = peer;
        continue;
      }
      byId.set(peer.id, {
        key: `id:${peer.id}`,
        name: peer.hostname,
        detail: `${formatId(peer.id)} \u00b7 ${peer.ip}:${peer.port} \u00b7 LAN`,
        online: true,
        busy: false,
        saved: savedByHost.has(peer.id),
        peer,
      });
    }
    const anonymous: Entry[] = [];
    for (const item of ownRecent) {
      if (item.hostId) {
        if (byId.has(item.hostId)) continue;
        byId.set(item.hostId, {
          key: `id:${item.hostId}`,
          name: item.label,
          detail: `${formatId(item.hostId)} \u00b7 ${relativeTime(item.at)}`,
          online: false,
          busy: false,
          saved: savedByHost.has(item.hostId),
          recent: item,
        });
      } else {
        anonymous.push({
          key: `recent:${item.target}-${item.at}`,
          name: item.label,
          detail: `${item.target} \u00b7 ${relativeTime(item.at)}`,
          online: false,
          busy: false,
          saved: false,
          recent: item,
        });
      }
    }
    return [...byId.values(), ...anonymous];
  }, [otherRelayDevices, peers, ownRecent, savedByHost]);

  const deviceGroups = [
    { title: "On relay", entries: deviceEntries.filter((entry) => entry.relay) },
    {
      title: "On your network",
      entries: deviceEntries.filter((entry) => !entry.relay && entry.peer),
    },
    {
      title: "Recent",
      entries: deviceEntries.filter((entry) => !entry.relay && !entry.peer),
    },
  ].filter((group) => group.entries.length > 0);

  const displayName = useMemo(() => {
    const monitor = monitors.find((item) => item.index === config.monitorIndex);
    if (!monitor) return "Primary display";
    return `Display ${monitor.index + 1}${monitor.primary ? " · Primary" : ""} — ${monitor.width}×${monitor.height}`;
  }, [config.monitorIndex, monitors]);

  const directAddress = `${local?.localIp || "127.0.0.1"}:${status?.port || config.hostPort}`;

  async function withHostBusy(action: () => Promise<unknown>) {
    if (hostBusy) return;
    setHostBusy(true);
    try {
      await action();
    } finally {
      setHostBusy(false);
    }
  }

  async function scan() {
    if (scanningRef.current) return;
    scanningRef.current = true;
    setScanning(true);
    try {
      const found = await api.discoverPeers(2400);
      setPeers(found);
      if (found.length === 0) {
        notify("No nearby devices answered. Ask the other device to start remote control.", "info");
      }
    } catch (error) {
      notify(errorText(error), "error");
    } finally {
      scanningRef.current = false;
      setScanning(false);
    }
  }

  async function loadRelayDevices() {
    if (relayDevicesRef.current) return;
    relayDevicesRef.current = true;
    setRelayDevicesLoading(true);
    setRelayDevicesError(null);
    try {
      setRelayDevices(await api.listRelayDevices());
    } catch (error) {
      setRelayDevices([]);
      setRelayDevicesError(errorText(error));
    } finally {
      relayDevicesRef.current = false;
      setRelayDevicesLoading(false);
    }
  }

  async function beginConnect(
    confirmed: ContactInfo & { inputTarget: string },
    initialPassword: string,
    mode: AuthMode,
  ) {
    if (connecting) return;
    setFormError(null);
    setConnecting(true);
    setConnectingMode(mode);
    const pending = onConnect(
      confirmed.inputTarget,
      initialPassword,
      preset,
      confirmed.address,
      mode,
    );
    connectPromise.current = pending;
    try {
      const info = await pending;
      if (info) {
        setPassword("");
        // The password is only known to be correct after the host accepts, so
        // save it now. A password loaded from the vault is already stored.
        // The host's full ID is not known for an IP:port contact until it
        // answers, so save under the greeting's ID rather than requiring one
        // up front.
        if (rememberRef.current && initialPassword && !loadedFromSaved.current) {
          await onSavePassword(
            info.hostId || confirmed.inputTarget,
            info.hostname || confirmed.hostname || confirmed.inputTarget,
            confirmed.inputTarget,
            initialPassword,
          );
        }
        // The session is open in its own tab. Drop the contact flow so going
        // back to Remote Control starts with an empty address field ready for
        // the next connection.
        resetContact();
        setTarget("");
        setRecent(readRecent());
      }
    } finally {
      connectPromise.current = null;
      setConnecting(false);
      setConnectingMode(null);
    }
  }

  async function startContact(targetToUse: string, expectedHostId?: string) {
    const cleanTarget = targetToUse.trim();
    if (!cleanTarget) {
      setFormError("Enter a remote ID or an IP address.");
      return;
    }
    if (connecting) return;
    const seq = ++contactSeq.current;
    setFormError(null);
    setContact(null);
    setPassword("");
    setRememberPassword(true);
    loadedFromSaved.current = false;
    setContacting(true);
    try {
      const found = await api.contactPeer(cleanTarget);
      if (seq !== contactSeq.current) return;
      setContact({ ...found, inputTarget: cleanTarget });
      const hostId = found.hostId || expectedHostId || "";
      const savedDevice =
        (hostId ? savedByHost.get(hostId) : undefined) ??
        savedByTarget.get(cleanTarget);
      let initialPassword = "";
      if (savedDevice) {
        const saved = await onLoadSavedPassword(savedDevice.hostId);
        if (seq !== contactSeq.current) return;
        if (saved !== null) {
          initialPassword = saved;
          loadedFromSaved.current = true;
          setPassword(saved);
          notify("Saved password loaded", "success");
        }
      }
      window.setTimeout(() => passwordRef.current?.focus(), 60);
      // A remembered password can connect immediately in password mode (the
      // host verifies it and never shows an approval prompt). Without one,
      // wait for the user to press Connect so a typed password can be used
      // directly instead of opening an approval request first.
      if (initialPassword) {
        void beginConnect({ ...found, inputTarget: cleanTarget }, initialPassword, "password");
      }
    } catch (error) {
      if (seq === contactSeq.current) setFormError(errorText(error));
    } finally {
      if (seq === contactSeq.current) setContacting(false);
    }
  }

  function resetContact() {
    contactSeq.current += 1;
    setContact(null);
    setPassword("");
    setRememberPassword(true);
    loadedFromSaved.current = false;
    setFormError(null);
    setContacting(false);
    window.setTimeout(() => {
      document.querySelector<HTMLInputElement>("#remote-target")?.focus();
    }, 30);
  }

  function chooseNearby(peer: Peer) {
    const next = `${peer.ip}:${peer.port}`;
    setTarget(next);
    void startContact(next, peer.id);
  }

  function chooseRecent(item: RecentSession) {
    setTarget(item.target);
    void startContact(item.target, item.hostId);
  }

  function chooseRelayDevice(device: RelayDevice, forceRelay = false) {
    if (device.busy) return;
    const next = forceRelay ? `relay:${device.id}` : device.id;
    setTarget(next);
    void startContact(next, device.id);
  }

  async function submitFlow(event: React.FormEvent) {
    event.preventDefault();
    if (!contact) {
      void startContact(target);
      return;
    }
    if (connecting) {
      // Only an approval request has a live stream that accepts a password
      // proof while waiting; a direct password connection is already using it.
      if (connectingMode !== "approval") return;
      if (!password) {
        setFormError("Enter the password, or wait for the target to accept.");
        return;
      }
      setFormError(null);
      try {
        // Capture the pending request before sending the proof: the connect
        // promise is cleared as soon as it settles.
        const pending = connectPromise.current;
        await api.sendPasswordProof(password);
        // The pending connect request resolves when the host accepts. Only
        // then is the password known to be correct and worth saving.
        const info = pending ? await pending : null;
        if (info) {
          onRememberSessionPassword(info.viewerId, password);
          if (rememberRef.current) {
            await onSavePassword(
              info.hostId || contact.inputTarget,
              info.hostname || contact.hostname || contact.inputTarget,
              contact.inputTarget,
              password,
            );
          }
        }
      } catch (error) {
        setFormError(errorText(error));
      }
      return;
    }
    // With a password, authenticate directly (password proof mode) — the
    // host never prompts to accept. With none, ask the host for approval.
    await beginConnect(contact, password, password ? "password" : "approval");
  }

  async function savePassword(event: React.FormEvent) {
    event.preventDefault();
    if (passwordBusy) return;
    if (passwordDraft.length < 6 || passwordDraft.length > 64) {
      setPasswordError("Use between 6 and 64 characters.");
      return;
    }
    setPasswordBusy(true);
    const saved = await onChangePassword(passwordDraft);
    setPasswordBusy(false);
    if (saved) {
      setEditingPassword(false);
      setPasswordError(null);
    }
  }

  let relayTone = "";
  let relaySummary = "not checked";
  if (running) {
    relayTone = status?.relay ? "ok" : "fail";
    relaySummary = status?.relay ? "connected" : "offline";
  } else if (testingRelay) {
    relaySummary = "checking…";
  } else if (config.relayUrl.trim() && config.relaySecret.trim().length < 16) {
    relayTone = "fail";
    relaySummary = "secret missing";
  } else if (relayCheck) {
    relayTone = relayCheck.ok ? "ok" : "fail";
    relaySummary = relayCheck.ok ? relayCheck.text : "unreachable";
  }

  return (
    <div className="page home-page">
      {connected && (
        <div className="session-banner" role="status">
          <span className="pulse-dot" />
          <div className="session-banner-text">
            <strong>Remote session in progress</strong>
            <span>
              {status?.peer} is connected
              {status && status.width > 0 ? ` · ${status.width}×${status.height}` : ""}
              {status ? ` · ${Math.round(status.fps)} fps` : ""}
            </span>
          </div>
          <span className={`mini-pill ${status?.allowInput ? "control" : "view"}`}>
            <MousePointer2 size={13} />
            {status?.allowInput ? "Full control" : "View only"}
          </span>
          <button
            className="button danger small"
            onClick={() => void withHostBusy(onStopHost)}
            disabled={hostBusy || serviceMode}
            title={serviceMode ? "The host is managed by the Windows service" : undefined}
          >
            End session
          </button>
        </div>
      )}

      <div className="home-grid">
        {/* Android and iOS run the viewer only: capture and input injection have
            no backend there, so the host half of this card is meaningless. */}
        {hostingSupported(local) && (
        <section className="card device-card">
          <div className="card-topline">
            <span className="panel-kicker">This device</span>
            <span className={`status-chip ${running ? "online" : ""}`}>
              <span className="status-dot" />
              {running ? (connected ? "In session" : "Online") : "Offline"}
            </span>
          </div>

          <div className="id-section">
            <div className="field-label">Your ID</div>
            <div className="id-line">
              <span className="id-value">{formatId(config.id)}</span>
              <CopyButton
                value={formatId(config.id)}
                label="Copy ID"
                onCopied={() => notify("ID copied", "success")}
              />
            </div>
            <div className="direct-address">
              <span>Direct address</span>
              <code>{directAddress}</code>
              <CopyButton
                value={directAddress}
                label="Copy address"
                onCopied={() => notify("Address copied", "success")}
              />
            </div>
            <div
              className="direct-address"
              title={config.relayUrl || "No relay server configured"}
            >
              <span>Relay</span>
              {config.relayUrl ? (
                <>
                  <code className={relayTone}>{relaySummary}</code>
                  <button
                    type="button"
                    className="relay-test-button"
                    onClick={() => void checkRelay(config.relayUrl, config.relaySecret)}
                    disabled={testingRelay || config.relaySecret.trim().length < 16}
                    title="Test relay connection"
                  >
                    {testingRelay ? (
                      <Loader2 size={12} className="spin" />
                    ) : (
                      <RefreshCw size={12} />
                    )}
                    {testingRelay ? "Testing" : "Test"}
                  </button>
                  <button
                    type="button"
                    className="relay-test-button"
                    onClick={() => setRelaySetupOpen(true)}
                    title="Change relay server or secret"
                  >
                    Change
                  </button>
                </>
              ) : (
                <>
                  <code>not configured</code>
                  <button
                    type="button"
                    className="relay-test-button"
                    onClick={() => setRelaySetupOpen(true)}
                  >
                    Set up
                  </button>
                </>
              )}
            </div>
            {config.relayUrl && !running && relayCheck && !relayCheck.ok && (
              <p className="relay-error">{relayCheck.text}</p>
            )}
          </div>

          <div className="divider" />

          <div className="password-section">
            <div className="field-label">Password</div>
            {editingPassword ? (
              <form className="password-edit" onSubmit={savePassword}>
                <input
                  className="password-input"
                  type="text"
                  value={passwordDraft}
                  maxLength={64}
                  autoFocus
                  spellCheck={false}
                  aria-label="New password"
                  onChange={(event) => {
                    setPasswordDraft(event.target.value);
                    setPasswordError(null);
                  }}
                />
                <button
                  type="submit"
                  className="button primary small"
                  disabled={passwordBusy || passwordDraft.length < 6}
                >
                  {passwordBusy ? "Saving…" : "Save"}
                </button>
                <button
                  type="button"
                  className="button secondary small"
                  disabled={passwordBusy}
                  onClick={() => {
                    setEditingPassword(false);
                    setPasswordError(null);
                  }}
                >
                  Cancel
                </button>
              </form>
            ) : (
              <div className="password-line">
                <code className="password-value">
                  {showPassword ? config.password : "••••••••••"}
                </code>
                <button
                  className="icon-button"
                  title={showPassword ? "Hide password" : "Show password"}
                  onClick={() => setShowPassword((value) => !value)}
                >
                  {showPassword ? <EyeOff size={16} /> : <Eye size={16} />}
                </button>
                <CopyButton
                  value={config.password}
                  label="Copy password"
                  onCopied={() => notify("Password copied", "success")}
                />
                <button
                  className="icon-button"
                  title="Change password"
                  onClick={() => {
                    setPasswordDraft(config.password);
                    setPasswordError(null);
                    setEditingPassword(true);
                  }}
                >
                  <Pencil size={16} />
                </button>
                <button
                  className="icon-button"
                  title="Generate a new password"
                  onClick={() => setShowRegen(true)}
                >
                  <RefreshCw size={16} />
                </button>
              </div>
            )}
            {passwordError && <p className="password-error">{passwordError}</p>}
            <p className="hint">
              {serviceMode
                ? "Changing the password here updates the Windows service. Input policy is managed in Settings."
                : running
                  ? "New connections use the current password. Active sessions stay connected."
                  : "Optional fallback for password access. The normal flow is an on-device approval."}
            </p>
          </div>

          <div className="divider" />

          <div className="host-toggle">
            <div className="host-toggle-text">
              <span className={`status-dot ${running ? "online" : "offline"}`} />
              <div>
                <strong>
                  {serviceMode
                    ? "Hosted by the Windows service"
                    : running
                      ? "Ready for connections"
                      : "Remote control is off"}
                </strong>
                <span>
                  {serviceMode
                    ? `Listening on port ${status?.port ?? config.hostPort} · managed by the Windows service`
                    : running
                      ? `Listening on port ${status?.port ?? config.hostPort}${
                          config.relayUrl
                            ? status?.relay
                              ? " · Relay connected"
                              : " · Relay offline"
                            : ""
                        }`
                      : "Start hosting to accept encrypted sessions on your LAN or relay."}
                </span>
              </div>
            </div>
            {serviceMode ? (
              <span className="saved-pill">Windows service</span>
            ) : (
              <button
                className={`button ${running ? "secondary" : "primary"} small`}
                onClick={() =>
                  void withHostBusy(async () => {
                    if (running) await onStopHost();
                    else await onStartHost();
                  })
                }
                disabled={hostBusy}
              >
                {hostBusy ? (
                  <Loader2 size={15} className="spin" />
                ) : running ? (
                  <Square size={14} />
                ) : (
                  <Play size={15} />
                )}
                {running ? "Stop" : "Start"}
              </button>
            )}
          </div>

          <div className="device-options">
            <div className="mini-field">
              <label htmlFor="home-monitor">
                <Monitor size={14} /> Shared display
              </label>
              <select
                id="home-monitor"
                value={config.monitorIndex}
                disabled={(running && !serviceMode) || monitors.length === 0}
                onChange={(event) =>
                  void withHostBusy(() => onMonitorChange(Number(event.target.value)))
                }
              >
                {monitors.length === 0 && <option value={0}>Primary display</option>}
                {monitors.map((monitor) => (
                  <option key={monitor.index} value={monitor.index}>
                    Display {monitor.index + 1}
                    {monitor.primary ? " · Primary" : ""} ({monitor.width}×{monitor.height})
                  </option>
                ))}
              </select>
              <span className="mini-hint">{displayName}</span>
            </div>

            <div className="mini-toggle">
              <div>
                <label>Allow remote input</label>
                <span>Mouse and keyboard control</span>
              </div>
              <Switch
                checked={config.allowInput}
                label="Allow remote input"
                onChange={(value) => void withHostBusy(() => onToggleAllowInput(value))}
              />
            </div>
          </div>

          <div className="device-footer">
            <LockKeyhole size={13} />
            <span>Keys never leave this device in plaintext.</span>
          </div>
        </section>
        )}

        <section className="card connect-card">
          <div className="card-topline">
            <span className="panel-kicker">New session</span>
            <span className="protocol-chip">
              Protocol v{local?.protocolVersion ?? 1}
            </span>
          </div>

          <h2>Connect to a remote device</h2>
          <p className="connect-sub">
            Enter a 9-digit rDesk ID on your LAN or through the relay, or a direct{" "}
            <code>IP:port</code> address.
          </p>

          {connectError && (
            <div className="form-error connect-error" role="alert">
              <span>{connectError}</span>
              <button type="button" onClick={onDismissConnectError}>
                Dismiss
              </button>
            </div>
          )}

          <form className="connect-form" onSubmit={submitFlow}>
            {!contact ? (
              <>
                <div className="form-field">
                  <label htmlFor="remote-target">Remote ID or address</label>
                  <div className="input-shell">
                    <Hash size={17} />
                    <input
                      id="remote-target"
                      value={target}
                      disabled={contacting}
                      onChange={(event) => {
                        setTarget(event.target.value);
                        setContact(null);
                        setPassword("");
                        setFormError(null);
                      }}
                      placeholder="123 456 789  or  203.0.113.20:47100"
                      autoComplete="off"
                      spellCheck={false}
                    />
                  </div>
                </div>

                {formError && <div className="form-error">{formError}</div>}

                <div className="contact-actions">
                  <span className="contact-hint">
                    We contact the device first. Then request access, or use the
                    password fallback.
                  </span>
                  <button
                    type="submit"
                    className="button primary connect-button"
                    disabled={contacting || !target.trim()}
                  >
                    {contacting ? (
                      <>
                        <Loader2 size={17} className="spin" /> Contacting…
                      </>
                    ) : (
                      <>
                        Continue <ArrowRight size={17} />
                      </>
                    )}
                  </button>
                </div>
              </>
            ) : (
              <>
                <div className="contact-result">
                  <div className="contact-icon">
                    <Monitor size={19} />
                  </div>
                  <div className="contact-info">
                    <strong>
                      {contact.hostId ? contact.hostname : "Remote device"}
                    </strong>
                    <span>
                      {contact.hostId
                        ? `${formatId(contact.hostId)} · ${
                            contact.address.startsWith("relay:") ? "via relay" : contact.address
                          }`
                        : contact.address}
                    </span>
                  </div>
                  <span className="contact-online">
                    <span className="status-dot online" /> Contacted
                  </span>
                  <button
                    type="button"
                    className="text-button"
                    disabled={connecting}
                    onClick={resetContact}
                  >
                    Change
                  </button>
                </div>

                <div className="form-field">
                  <label htmlFor="remote-password">Password (optional)</label>
                  <div className="input-shell">
                    <LockKeyhole size={17} />
                    <input
                      id="remote-password"
                      ref={passwordRef}
                      type={showConnectPassword ? "text" : "password"}
                      value={password}
                      onChange={(event) => {
                        setPassword(event.target.value);
                        setFormError(null);
                      }}
                      placeholder="Password shown on the remote device"
                      autoComplete="off"
                    />
                    <button
                      type="button"
                      className="input-action"
                      onClick={() => setShowConnectPassword((value) => !value)}
                      aria-label={showConnectPassword ? "Hide password" : "Show password"}
                    >
                      {showConnectPassword ? <EyeOff size={16} /> : <Eye size={16} />}
                    </button>
                  </div>
                  <span className="mini-hint">
                    Enter the device password to connect directly — no approval
                    needed on the target. Leave it blank and press Connect to ask
                    the target to accept instead.
                  </span>
                </div>

                <div className="mini-toggle">
                  <div>
                    <label>Remember password</label>
                    <span>Save it after connecting, encrypted with Windows DPAPI</span>
                  </div>
                  <Switch
                    checked={rememberPassword}
                    label="Remember password"
                    onChange={setRememberPassword}
                  />
                </div>

                {formError && <div className="form-error">{formError}</div>}

                {approvalWaiting && connecting && (
                  <div className="approval-wait">
                    <Loader2 size={18} className="spin" />
                    <div>
                      <strong>Waiting for {contact.hostname} to accept…</strong>
                      <span>
                        Compare code{" "}
                        <code>
                          {approvalWaiting.code.slice(0, 3)}{" "}
                          {approvalWaiting.code.slice(3)}
                        </code>{" "}
                        with the target machine
                      </span>
                    </div>
                  </div>
                )}

                <div className="connect-actions">
                  <div className="quality-inline">
                    <label htmlFor="home-quality">Quality</label>
                    <select
                      id="home-quality"
                      value={preset}
                      onChange={(event) => setPreset(event.target.value as PresetId)}
                    >
                      {Object.entries(PRESETS).map(([id, item]) => (
                        <option key={id} value={id}>
                          {item.label} · {item.fps} fps
                        </option>
                      ))}
                    </select>
                  </div>
                  <button
                    type="submit"
                    className="button primary connect-button"
                    disabled={
                      connecting &&
                      !(connectingMode === "approval" && password)
                    }
                  >
                    {connecting ? (
                      connectingMode === "approval" ? (
                        password ? (
                          <>
                            <KeyRound size={17} /> Use password
                          </>
                        ) : (
                          <>
                            <Loader2 size={17} className="spin" /> Waiting for target…
                          </>
                        )
                      ) : (
                        <>
                          <Loader2 size={17} className="spin" /> Connecting…
                        </>
                      )
                    ) : (
                      <>
                        Connect <ArrowRight size={17} />
                      </>
                    )}
                  </button>
                </div>
              </>
            )}
          </form>

          <div className="peer-tabs">
            <div className="tab-buttons">
              <strong>Devices</strong>
            </div>
            <button
              className="text-button"
              onClick={() => {
                if (config.relayUrl.trim()) void loadRelayDevices();
                void scan();
              }}
              disabled={relayDevicesLoading || scanning}
            >
              {relayDevicesLoading || scanning ? (
                <Loader2 size={14} className="spin" />
              ) : (
                <RefreshCw size={14} />
              )}
              {relayDevicesLoading || scanning ? "Refreshing" : "Refresh"}
            </button>
          </div>

          <div className="peer-list" role="tabpanel">
            {deviceEntries.length === 0 ? (
              <div className="empty-state">
                <Monitor size={24} />
                <strong>
                  {relayDevicesLoading || scanning
                    ? "Looking for devices\u2026"
                    : "No devices found yet"}
                </strong>
                <span>
                  {config.relayUrl.trim()
                    ? "Start remote control on another device that uses this relay, scan the LAN, or enter an ID/IP above."
                    : "Set up a relay, scan the LAN (Refresh), or connect with an IP address above."}
                </span>
              </div>
            ) : (
              <>
                {deviceGroups.map((group) => (
                  <div key={group.title}>
                    <h4 className="device-group-title">
                      {group.title}
                      <span className="device-group-count">{group.entries.length}</span>
                    </h4>
                    <div className="device-grid">
                      {group.entries.map((entry) => (
                        <button
                          key={entry.key}
                          className="device-card"
                          disabled={entry.busy}
                          title={
                            entry.relay && !entry.busy
                              ? "Uses a direct LAN/Tailscale route when reachable. Ctrl-click to force the relay."
                              : undefined
                          }
                          onClick={(event) => {
                            if (entry.relay) {
                              chooseRelayDevice(entry.relay, event.ctrlKey || event.metaKey);
                            } else if (entry.peer) {
                              chooseNearby(entry.peer);
                            } else if (entry.recent) {
                              chooseRecent(entry.recent);
                            }
                          }}
                        >
                          <span className="device-card-head">
                            <span className={`peer-avatar${entry.online ? " online" : ""}`}>
                              <Monitor size={16} />
                            </span>
                            <strong>{entry.name}</strong>
                          </span>
                          <span className="device-detail">{entry.detail}</span>
                          <span className="device-card-foot">
                            {entry.busy ? (
                              <span className="saved-pill">In session</span>
                            ) : entry.saved ? (
                              <span className="saved-pill">
                                <KeyRound size={11} /> Saved
                              </span>
                            ) : (
                              <span />
                            )}
                            <span className="peer-action">
                              {entry.busy ? "Busy" : "Use"}
                            </span>
                          </span>
                        </button>
                      ))}
                    </div>
                  </div>
                ))}
                {relayDevicesError && config.relayUrl.trim() && (
                  <p className="peer-hint">Relay list unavailable: {relayDevicesError}</p>
                )}
              </>
            )}
          </div>

          <div className="connect-footer">
            <ShieldCheck size={14} />
            <span>
              Host-approved or password-authenticated, and encrypted. Only connect to
              devices you own or are authorized to access.
            </span>
          </div>
        </section>
      </div>

      <footer className="page-footer">
        <div className="footer-status">
          <span className={`status-dot ${running ? "online" : "offline"}`} />
          <span>
            {running
              ? `Host ready on ${directAddress}`
              : "Host is not listening. Start remote control when you are ready."}
          </span>
        </div>
        <button className="text-button" onClick={onOpenSettings}>
          Connection settings
          <ArrowRight size={14} />
        </button>
      </footer>

      <ConfirmDialog
        open={showRegen}
        title="Generate a new password?"
        description={
          <>
            The current password will stop working immediately. Any active viewer will
            stay connected, but new sessions will need the new password.
          </>
        }
        confirmLabel="Generate password"
        onCancel={() => setShowRegen(false)}
        onConfirm={async () => {
          setShowRegen(false);
          await onRegeneratePassword();
        }}
      />

      <RelaySetupDialog
        open={relaySetupOpen}
        initialUrl={config.relayUrl}
        initialSecret={config.relaySecret}
        onClose={() => setRelaySetupOpen(false)}
        onApply={onApplyRelay}
      />
    </div>
  );
}
