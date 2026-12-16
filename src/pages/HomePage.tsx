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
  formatAppVersion,
  formatId,
  isMobilePlatform,
  isOlderVersion,
  monitorOptionLabel,
  type AppConfig,
  type HostStatus,
  type LocalInfo,
  type Monitor as MonitorInfo,
  type Peer,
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
  viewerVersion: string;
  remoteUpdateEnabled: boolean;
  onStartHost: () => Promise<boolean>;
  onStopHost: () => Promise<boolean>;
  onToggleAllowInput: (enabled: boolean) => Promise<boolean>;
  onToggleAllowMultipleViewers: (enabled: boolean) => Promise<boolean>;
  onMonitorChange: (index: number) => Promise<boolean>;
  onOpenConnection: (request: {
    target: string;
    hostname?: string;
    hostId?: string;
    version?: string;
  }) => void;
  savedDevices: SavedDevice[];
  onChangePassword: (password: string) => Promise<boolean>;
  onRegeneratePassword: () => Promise<boolean>;
  onOpenSettings: () => void;
  onApplyRelay: (url: string, secret: string) => Promise<void>;
  notify: (message: string, kind?: ToastKind) => void;
}

export function HomePage({
  config,
  status,
  local,
  monitors,
  serviceMode,
  viewerVersion,
  remoteUpdateEnabled,
  onStartHost,
  onStopHost,
  onToggleAllowInput,
  onToggleAllowMultipleViewers,
  onMonitorChange,
  onOpenConnection,
  savedDevices,
  onChangePassword,
  onRegeneratePassword,
  onOpenSettings,
  onApplyRelay,
  notify,
}: HomePageProps) {
  const running = !!status?.running;
  const connected = !!status?.connected;
  const [showPassword, setShowPassword] = useState(false);
  const [target, setTarget] = useState("");
  const [showRegen, setShowRegen] = useState(false);
  const [editingPassword, setEditingPassword] = useState(false);
  const [passwordDraft, setPasswordDraft] = useState("");
  const [passwordBusy, setPasswordBusy] = useState(false);
  const [passwordError, setPasswordError] = useState<string | null>(null);
  const [relaySetupOpen, setRelaySetupOpen] = useState(false);
  const [hostBusy, setHostBusy] = useState(false);
  const [recent, setRecent] = useState<RecentSession[]>([]);
  const [peers, setPeers] = useState<Peer[]>([]);
  const [scanning, setScanning] = useState(false);
  const [relayDevices, setRelayDevices] = useState<RelayDevice[]>([]);
  const [relayDevicesLoading, setRelayDevicesLoading] = useState(false);
  const [relayDevicesError, setRelayDevicesError] = useState<string | null>(null);
  const [updatingRelayHost, setUpdatingRelayHost] = useState<string | null>(null);
  const [testingRelay, setTestingRelay] = useState(false);
  const [relayCheck, setRelayCheck] = useState<{ ok: boolean; text: string } | null>(
    null,
  );
  const scanningRef = useRef(false);
  const relayDevicesRef = useRef(false);
  const lastRelayCheck = useRef("");

  useEffect(() => {
    setRecent(readRecent());
    void scan();
  }, []);

  // The relay list is a live snapshot, so refresh it while Home is open.
  useEffect(() => {
    if (!config.relayUrl.trim()) return;
    void loadRelayDevices();
    const timer = window.setInterval(() => void loadRelayDevices(), 10000);
    return () => window.clearInterval(timer);
  }, [config.relayUrl, config.relaySecret]);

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
    return monitorOptionLabel(monitor);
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

  function chooseNearby(peer: Peer) {
    onOpenConnection({
      target: `${peer.ip}:${peer.port}`,
      hostname: peer.hostname,
      hostId: peer.id,
    });
  }

  function chooseRecent(item: RecentSession) {
    onOpenConnection({
      target: item.target,
      hostname: item.label,
      hostId: item.hostId || undefined,
    });
  }

  function chooseRelayDevice(device: RelayDevice, forceRelay = false) {
    if (device.busy) return;
    onOpenConnection({
      target: forceRelay ? `relay:${device.id}` : device.id,
      hostname: device.name || "Unnamed device",
      hostId: device.id,
      version: device.version || undefined,
    });
  }

  async function updateRelayHost(device: RelayDevice) {
    if (updatingRelayHost) return;
    const label = device.name || formatId(device.id);
    setUpdatingRelayHost(device.id);
    notify(`Requesting immediate update for ${label}…`, "info");
    try {
      let password = "";
      if (savedByHost.has(device.id)) {
        password =
          (await api.getSavedPassword(device.id).catch(() => null)) || "";
      }
      const message = await api.requestRemoteUpdate(
        `relay:${device.id}`,
        password,
      );
      notify(message || `Update started on ${label}`, "success");
    } catch (error) {
      notify(`Remote update failed for ${label}: ${errorText(error)}`, "error");
    } finally {
      setUpdatingRelayHost(null);
    }
  }

  function submitFlow(event: React.FormEvent) {
    event.preventDefault();
    const cleanTarget = target.trim();
    if (!cleanTarget) return;
    onOpenConnection({ target: cleanTarget });
    setTarget("");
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
                <Monitor size={14} /> Default display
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
                    {monitorOptionLabel(monitor)}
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

            <div className="mini-toggle">
              <div>
                <label>Allow multiple viewers</label>
                <span>Extra viewers join view-only</span>
              </div>
              <Switch
                checked={config.allowMultipleViewers}
                label="Allow multiple viewers"
                onChange={(value) =>
                  void withHostBusy(() => onToggleAllowMultipleViewers(value))
                }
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

          <form className="connect-form" onSubmit={submitFlow}>
            <div className="form-field">
              <label htmlFor="remote-target">Remote ID or address</label>
              <div className="input-shell">
                <Hash size={17} />
                <input
                  id="remote-target"
                  value={target}
                  onChange={(event) => setTarget(event.target.value)}
                  placeholder="123 456 789  or  203.0.113.20:47100"
                  autoComplete="off"
                  spellCheck={false}
                />
              </div>
            </div>

            <div className="contact-actions">
              <span className="contact-hint">
                Opens a connection tab right away with the device details, where you
                can enter the password or request approval.
              </span>
              <button
                type="submit"
                className="button primary connect-button"
                disabled={!target.trim()}
              >
                Connect <ArrowRight size={17} />
              </button>
            </div>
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
                      {group.entries.map((entry) => {
                        const showUpdate =
                          remoteUpdateEnabled &&
                          !!entry.relay &&
                          !!viewerVersion &&
                          isOlderVersion(entry.relay.version, viewerVersion);
                        const busy =
                          !!entry.relay && updatingRelayHost === entry.relay.id;
                        return (
                          <div
                            key={entry.key}
                            className={`device-card-wrap ${
                              showUpdate ? "has-update" : ""
                            }`}
                          >
                            <button
                              className="device-card"
                              disabled={entry.busy}
                              title={
                                entry.relay && !entry.busy
                                  ? "Uses a direct LAN/Tailscale route when reachable. Ctrl-click to force the relay."
                                  : undefined
                              }
                              onClick={(event) => {
                                if (entry.relay) {
                                  chooseRelayDevice(
                                    entry.relay,
                                    event.ctrlKey || event.metaKey,
                                  );
                                } else if (entry.peer) {
                                  chooseNearby(entry.peer);
                                } else if (entry.recent) {
                                  chooseRecent(entry.recent);
                                }
                              }}
                            >
                              <span className="device-card-head">
                                <span
                                  className={`peer-avatar${
                                    entry.online ? " online" : ""
                                  }`}
                                >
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
                            {showUpdate && entry.relay && (
                              <button
                                type="button"
                                className="device-card-update"
                                disabled={!!updatingRelayHost}
                                onClick={(event) => {
                                  event.preventDefault();
                                  event.stopPropagation();
                                  void updateRelayHost(entry.relay!);
                                }}
                                title={`Install rDesk ${formatAppVersion(
                                  viewerVersion,
                                )} on ${entry.name} now without opening a session`}
                              >
                                <RefreshCw
                                  size={11}
                                  className={busy ? "spin" : undefined}
                                />
                                <span>{busy ? "Updating…" : "Update"}</span>
                              </button>
                            )}
                          </div>
                        );
                      })}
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
