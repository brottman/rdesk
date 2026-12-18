import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import {
  ArrowRight,
  BookUser,
  Copy,
  Eye,
  EyeOff,
  FolderOpen,
  Globe,
  Hash,
  History,
  KeyRound,
  Loader2,
  LockKeyhole,
  Monitor,
  Pencil,
  Play,
  RefreshCw,
  RotateCcw,
  ShieldCheck,
  Square,
  Terminal,
  Trash2,
} from "lucide-react";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { ContextMenu } from "../components/ContextMenu";
import { CopyButton } from "../components/CopyButton";
import { RelaySetupDialog } from "../components/RelaySetupDialog";
import { Switch } from "../components/Switch";
import { api, errorText } from "../lib/api";
import { copyText } from "../lib/clipboard";
import { readRecent, relativeTime, type RecentSession } from "../lib/recent";
import {
  formatAppVersion,
  formatId,
  isMobilePlatform,
  isOlderVersion,
  monitorOptionLabel,
  versionHealth,
  type AddressBookEntry,
  type AppConfig,
  type HostStatus,
  type LocalInfo,
  type MachineRestartRequest,
  type Monitor as MonitorInfo,
  type Peer,
  type RelayDevice,
  type SavedDevice,
  type WindowsUpdateRequest,
} from "../lib/types";
import type { ToastKind } from "../components/Toast";

/** Capture and input injection are desktop-only, so the host card is too. */
function hostingSupported(local: LocalInfo | null): boolean {
  return !isMobilePlatform(local?.platform);
}

type HostTab = "saved" | "recent" | "relay";

type HostDetailPart = string | { version: string };

function cleanDetailParts(
  parts: Array<HostDetailPart | null | undefined | false>,
): HostDetailPart[] {
  return parts.filter((part): part is HostDetailPart => {
    if (!part) return false;
    return typeof part !== "string" || part.length > 0;
  });
}

interface HostEntry {
  key: string;
  name: string;
  detail: HostDetailPart[];
  online: boolean;
  busy: boolean;
  saved: boolean;
  relay?: RelayDevice;
  peer?: Peer;
  recent?: RecentSession;
  book?: AddressBookEntry;
}

/** Returns the 9-digit device ID from an explicit ID or a target string. */
function hostIdFor(hostId: string | undefined, target: string | undefined): string {
  if (hostId) return hostId.replace(/[\s-]/g, "");
  const clean = (target || "")
    .trim()
    .replace(/^relay:/i, "")
    .replace(/[\s-]/g, "");
  return /^[1-9]\d{8}$/.test(clean) ? clean : "";
}

interface HostPresence {
  relay?: RelayDevice;
  peer?: Peer;
  online: boolean;
}

/** Match a saved/recent host against live relay devices and LAN peers. */
function findHostPresence(
  hostId: string | undefined,
  target: string | undefined,
  relayById: Map<string, RelayDevice>,
  peerById: Map<string, Peer>,
  peerByAddr: Map<string, Peer>,
): HostPresence {
  const id = hostIdFor(hostId, target);
  const clean = (target || "").trim().replace(/^relay:/i, "");
  const relay = id ? relayById.get(id) : undefined;
  const peer = (id ? peerById.get(id) : undefined) ?? peerByAddr.get(clean);
  return { relay, peer, online: !!relay || !!peer };
}

interface HomePageProps {
  config: AppConfig;
  status: HostStatus | null;
  local: LocalInfo | null;
  monitors: MonitorInfo[];
  serviceMode: boolean;
  viewerVersion: string;
  remoteUpdateEnabled: boolean;
  addressBook: AddressBookEntry[];
  onStartHost: () => Promise<boolean>;
  onStopHost: () => Promise<boolean>;
  onToggleAllowMultipleViewers: (enabled: boolean) => Promise<boolean>;
  onMonitorChange: (index: number) => Promise<boolean>;
  onOpenConnection: (request: {
    target: string;
    hostname?: string;
    hostId?: string;
    version?: string;
    tool?: "cli" | "files";
  }) => void;
  onRestartMachine: (request: MachineRestartRequest) => void;
  onWindowsUpdate: (request: WindowsUpdateRequest) => void;
  onForgetPassword: (hostId: string) => Promise<boolean>;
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
  addressBook,
  onStartHost,
  onStopHost,
  onToggleAllowMultipleViewers,
  onMonitorChange,
  onOpenConnection,
  onRestartMachine,
  onWindowsUpdate,
  onForgetPassword,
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
  const [tab, setTab] = useState<HostTab>("saved");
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
  const [updatingRelayHosts, setUpdatingRelayHosts] = useState<Set<string>>(
    new Set(),
  );
  const [updatingAllHosts, setUpdatingAllHosts] = useState(false);
  const [restartMenu, setRestartMenu] = useState<{
    x: number;
    y: number;
    target: string;
    hostId: string;
    hostname: string;
    entry: HostEntry;
  } | null>(null);
  const [testingRelay, setTestingRelay] = useState(false);
  const [relayCheck, setRelayCheck] = useState<{ ok: boolean; text: string } | null>(
    null,
  );
  const scanningRef = useRef(false);
  const relayDevicesRef = useRef(false);
  const updatingRelayHostsRef = useRef(new Set<string>());
  const lastRelayCheck = useRef("");

  useEffect(() => {
    setRecent(readRecent());
    void scan();
    const timer = window.setInterval(() => void scan(true), 15000);
    return () => window.clearInterval(timer);
  }, []);

  // Remote update mode owns the Relay tab: turning it off hides the tab, and
  // enabling it focuses Relay so the Update actions are visible.
  useEffect(() => {
    if (!remoteUpdateEnabled && tab === "relay") setTab("saved");
  }, [remoteUpdateEnabled, tab]);

  useEffect(() => {
    if (remoteUpdateEnabled) setTab("relay");
  }, [remoteUpdateEnabled]);

  // The relay list is a live presence snapshot for both the Relay tab and the
  // Online/Offline badges on Saved and Recent hosts, so poll it whenever a
  // relay is configured even while the Relay tab itself is hidden.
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

  const relayById = useMemo(
    () => new Map(otherRelayDevices.map((device) => [device.id, device])),
    [otherRelayDevices],
  );

  const peerById = useMemo(
    () => new Map(peers.map((peer) => [peer.id, peer])),
    [peers],
  );

  const peerByAddr = useMemo(
    () => new Map(peers.map((peer) => [`${peer.ip}:${peer.port}`, peer])),
    [peers],
  );

  // A self-connection is useful for testing but never belongs in the picker.
  const ownRecent = useMemo(
    () => recent.filter((item) => !config.id || item.hostId !== config.id),
    [recent, config.id],
  );

  const savedHostEntries = useMemo<HostEntry[]>(
    () =>
      addressBook
        .filter(
          (entry) =>
            !config.id ||
            (entry.hostId !== config.id && entry.target !== config.id),
        )
        .map((entry) => {
          const presence = findHostPresence(
            entry.hostId,
            entry.target,
            relayById,
            peerById,
            peerByAddr,
          );
          const idText = entry.hostId ? formatId(entry.hostId) : "";
          const cleanTarget = entry.target.replace(/^relay:/i, "");
          const version = presence.peer?.version || presence.relay?.version || "";
          const detail = cleanDetailParts([
            idText || entry.target,
            version ? { version } : null,
            entry.hostId && cleanTarget !== entry.hostId ? entry.target : null,
            entry.lastConnected
              ? `connected ${relativeTime(entry.lastConnected)}`
              : null,
          ]);
          return {
            key: `book:${entry.id}`,
            name:
              entry.label ||
              (entry.hostId ? formatId(entry.hostId) : entry.target),
            detail,
            online: presence.online,
            busy: !!presence.relay?.busy,
            saved: !!entry.hostId && savedByHost.has(entry.hostId),
            relay: presence.relay,
            peer: presence.peer,
            book: entry,
          };
        }),
    [addressBook, config.id, savedByHost, relayById, peerById, peerByAddr],
  );

  const recentHostEntries = useMemo<HostEntry[]>(
    () =>
      ownRecent.map((item) => {
        const presence = findHostPresence(
          item.hostId,
          item.target,
          relayById,
          peerById,
          peerByAddr,
        );
        const version = presence.peer?.version || presence.relay?.version || "";
        return {
          key: item.hostId
            ? `id:${item.hostId}`
            : `recent:${item.target}-${item.at}`,
          name: item.label,
          detail: cleanDetailParts([
            item.hostId ? formatId(item.hostId) : item.target,
            version ? { version } : null,
            relativeTime(item.at),
          ]),
          online: presence.online,
          busy: !!presence.relay?.busy,
          saved: !!item.hostId && savedByHost.has(item.hostId),
          relay: presence.relay,
          peer: presence.peer,
          recent: item,
        };
      }),
    [ownRecent, savedByHost, relayById, peerById, peerByAddr],
  );

  const nearbyHostEntries = useMemo<HostEntry[]>(() => {
    const recentIds = new Set(
      ownRecent.map((item) => item.hostId).filter(Boolean),
    );
    return peers
      .filter((peer) => !recentIds.has(peer.id))
      .map((peer) => {
        const relay = relayById.get(peer.id);
        return {
          key: `peer:${peer.id}`,
          name: peer.hostname,
          detail: cleanDetailParts([
            formatId(peer.id),
            peer.version || relay?.version
              ? { version: peer.version || relay?.version || "" }
              : null,
            `${peer.ip}:${peer.port}`,
            "LAN",
          ]),
          online: true,
          busy: !!relay?.busy,
          saved: savedByHost.has(peer.id),
          relay,
          peer,
        };
      });
  }, [ownRecent, peers, savedByHost, relayById]);

  const relayHostEntries = useMemo<HostEntry[]>(
    () =>
      otherRelayDevices.map((device) => {
        const peer = peerById.get(device.id);
        const version = peer?.version || device.version;
        return {
          key: `id:${device.id}`,
          name: device.name || "Unnamed device",
          detail: cleanDetailParts([
            formatId(device.id),
            version ? { version } : null,
            "via relay",
          ]),
          online: true,
          busy: device.busy,
          saved: savedByHost.has(device.id),
          relay: device,
          peer,
        };
      }),
    [otherRelayDevices, savedByHost, peerById],
  );

  const updateableRelayDevices = useMemo(
    () =>
      otherRelayDevices.filter(
        (device) =>
          !!viewerVersion && isOlderVersion(device.version, viewerVersion),
      ),
    [otherRelayDevices, viewerVersion],
  );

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

  async function scan(silent = false) {
    if (scanningRef.current) return;
    scanningRef.current = true;
    if (!silent) setScanning(true);
    try {
      const found = await api.discoverPeers(2400);
      setPeers(found);
      if (!silent && found.length === 0) {
        notify("No nearby devices answered. Ask the other device to start remote control.", "info");
      }
    } catch (error) {
      if (!silent) notify(errorText(error), "error");
    } finally {
      scanningRef.current = false;
      if (!silent) setScanning(false);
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

  function chooseNearby(peer: Peer, tool?: "cli" | "files") {
    onOpenConnection({
      target: `${peer.ip}:${peer.port}`,
      hostname: peer.hostname,
      hostId: peer.id,
      tool,
    });
  }

  function chooseRecent(item: RecentSession, tool?: "cli" | "files") {
    onOpenConnection({
      target: item.target,
      hostname: item.label,
      hostId: item.hostId || undefined,
      tool,
    });
  }

  function chooseRelayDevice(
    device: RelayDevice,
    forceRelay = false,
    tool?: "cli" | "files",
  ) {
    if (device.busy && !tool) return;
    onOpenConnection({
      target: forceRelay ? `relay:${device.id}` : device.id,
      hostname: device.name || "Unnamed device",
      hostId: device.id,
      version: device.version || undefined,
      tool,
    });
  }

  async function updateRelayHost(
    device: RelayDevice,
    quietSuccess = false,
  ): Promise<boolean> {
    if (updatingRelayHostsRef.current.has(device.id)) return false;
    updatingRelayHostsRef.current.add(device.id);
    setUpdatingRelayHosts(new Set(updatingRelayHostsRef.current));
    const label = device.name || formatId(device.id);
    if (!quietSuccess) {
      notify(`Requesting immediate update for ${label}…`, "info");
    }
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
      if (!quietSuccess) {
        notify(message || `Update started on ${label}`, "success");
      }
      return true;
    } catch (error) {
      notify(`Remote update failed for ${label}: ${errorText(error)}`, "error");
      return false;
    } finally {
      updatingRelayHostsRef.current.delete(device.id);
      setUpdatingRelayHosts(new Set(updatingRelayHostsRef.current));
    }
  }

  async function updateHostEntry(entry: HostEntry) {
    if (entry.relay) {
      await updateRelayHost(entry.relay);
      return;
    }
    const target = entry.peer
      ? `${entry.peer.ip}:${entry.peer.port}`
      : entry.recent?.target || entry.book?.target || "";
    const hostId = entry.peer?.id || entry.recent?.hostId || entry.book?.hostId || "";
    const label = entry.name || (hostId ? formatId(hostId) : target);
    if (!target) {
      notify(`No address is known for ${label}.`, "info");
      return;
    }
    if (hostId && updatingRelayHostsRef.current.has(hostId)) return;
    if (hostId) {
      updatingRelayHostsRef.current.add(hostId);
      setUpdatingRelayHosts(new Set(updatingRelayHostsRef.current));
    }
    notify(`Requesting immediate update for ${label}…`, "info");
    try {
      let password = "";
      if (hostId && savedByHost.has(hostId)) {
        password = (await api.getSavedPassword(hostId).catch(() => null)) || "";
      }
      const message = await api.requestRemoteUpdate(target, password);
      notify(message || `Update started on ${label}`, "success");
    } catch (error) {
      notify(`Remote update failed for ${label}: ${errorText(error)}`, "error");
    } finally {
      if (hostId) {
        updatingRelayHostsRef.current.delete(hostId);
        setUpdatingRelayHosts(new Set(updatingRelayHostsRef.current));
      }
    }
  }

  async function copyDeviceId(hostId: string) {
    if (!hostId) {
      notify("No device ID is known for this host yet.", "info");
      return;
    }
    if (await copyText(formatId(hostId))) {
      notify("Device ID copied", "success");
    } else {
      notify("Could not copy the device ID", "error");
    }
  }

  async function updateAllRelayHosts() {
    if (updatingAllHosts) return;
    const targets = updateableRelayDevices.filter(
      (device) => !updatingRelayHostsRef.current.has(device.id),
    );
    if (targets.length === 0) return;
    setUpdatingAllHosts(true);
    notify(
      `Requesting immediate updates for ${targets.length} online machine${
        targets.length === 1 ? "" : "s"
      }…`,
      "info",
    );
    try {
      const results = await Promise.all(
        targets.map((device) => updateRelayHost(device, true)),
      );
      const succeeded = results.filter(Boolean).length;
      const failed = results.length - succeeded;
      if (failed === 0) {
        notify(
          `Update started on ${succeeded} machine${
            succeeded === 1 ? "" : "s"
          }`,
          "success",
        );
      } else {
        notify(
          `Update started on ${succeeded} machine${
            succeeded === 1 ? "" : "s"}; ${failed} failed`,
          "error",
        );
      }
      if (succeeded > 0) void loadRelayDevices();
    } finally {
      setUpdatingAllHosts(false);
    }
  }

  function submitFlow(event: React.FormEvent) {
    event.preventDefault();
    const cleanTarget = target.trim();
    if (!cleanTarget) return;
    onOpenConnection({ target: cleanTarget });
    setTarget("");
  }

  function openHostEntry(
    entry: HostEntry,
    forceRelay = false,
    tool?: "cli" | "files",
  ) {
    if (entry.relay) {
      chooseRelayDevice(entry.relay, forceRelay, tool);
    } else if (entry.peer) {
      chooseNearby(entry.peer, tool);
    } else if (entry.recent) {
      chooseRecent(entry.recent, tool);
    } else if (entry.book) {
      onOpenConnection({
        target: entry.book.target,
        hostname:
          entry.book.label || entry.book.hostId || entry.book.target,
        hostId: entry.book.hostId || undefined,
        tool,
      });
    }
  }

  function restartTargetFor(entry: HostEntry): { target: string; hostId: string } | null {
    if (entry.relay) {
      return { target: entry.relay.id, hostId: entry.relay.id };
    }
    if (entry.peer) {
      return {
        target: `${entry.peer.ip}:${entry.peer.port}`,
        hostId: entry.peer.id,
      };
    }
    if (entry.recent) {
      return {
        target: entry.recent.target,
        hostId: hostIdFor(entry.recent.hostId, entry.recent.target),
      };
    }
    if (entry.book) {
      return {
        target: entry.book.target,
        hostId: entry.book.hostId || hostIdFor(undefined, entry.book.target),
      };
    }
    return null;
  }

  function renderHostEntries(entries: HostEntry[]) {
    return (
      <div className="device-grid">
        {entries.map((entry) => {
          const showUpdate =
            remoteUpdateEnabled &&
            tab === "relay" &&
            !!entry.relay &&
            !!viewerVersion &&
            isOlderVersion(entry.relay.version, viewerVersion);
          const busy =
            !!entry.relay && updatingRelayHosts.has(entry.relay.id);
          return (
            <div
              key={entry.key}
              className={`device-card-wrap ${showUpdate ? "has-update" : ""}`}
              onContextMenu={(event) => {
                const restart = restartTargetFor(entry);
                if (!restart) return;
                event.preventDefault();
                event.stopPropagation();
                setRestartMenu({
                  x: event.clientX,
                  y: event.clientY,
                  target: restart.target,
                  hostId: restart.hostId,
                  hostname: entry.name,
                  entry,
                });
              }}
            >
              <button
                className="device-card"
                disabled={entry.busy}
                title={
                  entry.relay && !entry.busy
                    ? "Uses a direct LAN/Tailscale route when reachable. Ctrl-click to force the relay."
                    : undefined
                }
                onClick={(event) =>
                  openHostEntry(entry, event.ctrlKey || event.metaKey)
                }
              >
                <span className="device-card-head">
                  <span
                    className={`peer-avatar${entry.online ? " online" : ""}`}
                  >
                    <Monitor size={16} />
                  </span>
                  <strong>{entry.name}</strong>
                </span>
                <span className="device-detail">
                  {entry.detail.map((part, index) => {
                    if (typeof part === "string") {
                      return (
                        <Fragment key={index}>
                          {index > 0 ? " \u00b7 " : ""}
                          {part}
                        </Fragment>
                      );
                    }
                    const health = versionHealth(part.version, viewerVersion);
                    return (
                      <Fragment key={index}>
                        {index > 0 ? " \u00b7 " : ""}
                        <span
                          className={
                            health === "current"
                              ? "device-version"
                              : `device-version version-${health}`
                          }
                          title={
                            health === "danger"
                              ? "This device is on a significantly older release"
                              : health === "warning"
                                ? "This device is on an older release"
                                : undefined
                          }
                        >
                          {formatAppVersion(part.version)}
                        </span>
                      </Fragment>
                    );
                  })}
                </span>
                <span className="device-card-foot">
                  <span className="device-card-status">
                    <span
                      className={`presence-badge ${
                        entry.online ? "online" : "offline"
                      }`}
                    >
                      <span className="presence-dot" aria-hidden="true" />
                      {entry.online ? "Online" : "Offline"}
                    </span>
                    {entry.busy ? (
                      <span className="saved-pill">In session</span>
                    ) : entry.saved ? (
                      <span
                        className="saved-key"
                        title="Saved password for this host"
                        aria-label="Saved password for this host"
                      >
                        <KeyRound size={12} />
                      </span>
                    ) : null}
                  </span>
                  <span className="peer-action">
                    {entry.busy ? "Busy" : "Use"}
                  </span>
                </span>
              </button>
              {showUpdate && entry.relay && (
                <button
                  type="button"
                  className="device-card-update"
                  disabled={busy}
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
    );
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
                ? "Changing the password here updates the Windows service."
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
            <div className="tab-buttons" role="tablist" aria-label="Host lists">
              <button
                type="button"
                role="tab"
                aria-selected={tab === "saved"}
                className={tab === "saved" ? "active" : ""}
                onClick={() => setTab("saved")}
              >
                <BookUser size={15} /> Saved
              </button>
              <button
                type="button"
                role="tab"
                aria-selected={tab === "recent"}
                className={tab === "recent" ? "active" : ""}
                onClick={() => setTab("recent")}
              >
                <History size={15} /> Recent
              </button>
              {remoteUpdateEnabled && (
                <button
                  type="button"
                  role="tab"
                  aria-selected={tab === "relay"}
                  className={tab === "relay" ? "active" : ""}
                  onClick={() => setTab("relay")}
                >
                  <Globe size={15} /> Relay
                </button>
              )}
            </div>
            {tab === "recent" ? (
              <button
                className="text-button"
                onClick={() => void scan()}
                disabled={scanning}
              >
                {scanning ? (
                  <Loader2 size={14} className="spin" />
                ) : (
                  <RefreshCw size={14} />
                )}
                {scanning ? "Scanning" : "Scan LAN"}
              </button>
            ) : tab === "relay" ? (
              <div className="peer-tab-actions">
                {remoteUpdateEnabled && (
                  <button
                    type="button"
                    className="text-button"
                    onClick={() => void updateAllRelayHosts()}
                    disabled={
                      updatingAllHosts || updateableRelayDevices.length === 0
                    }
                    title={
                      updateableRelayDevices.length === 0
                        ? "All online machines are up to date"
                        : `Install ${formatAppVersion(
                            viewerVersion,
                          )} on ${updateableRelayDevices.length} online machine${
                            updateableRelayDevices.length === 1 ? "" : "s"
                          }`
                    }
                  >
                    <RefreshCw
                      size={14}
                      className={updatingAllHosts ? "spin" : undefined}
                    />
                    {updatingAllHosts
                      ? "Updating all…"
                      : `Update all${
                          updateableRelayDevices.length
                            ? ` (${updateableRelayDevices.length})`
                            : ""
                        }`}
                  </button>
                )}
                <button
                  className="text-button"
                  onClick={() => void loadRelayDevices()}
                  disabled={relayDevicesLoading}
                >
                  {relayDevicesLoading ? (
                    <Loader2 size={14} className="spin" />
                  ) : (
                    <RefreshCw size={14} />
                  )}
                  {relayDevicesLoading ? "Refreshing" : "Refresh"}
                </button>
              </div>
            ) : null}
          </div>

          <div className="peer-list" role="tabpanel">
            {tab === "saved" ? (
              savedHostEntries.length === 0 ? (
                <div className="empty-state">
                  <BookUser size={24} />
                  <strong>No saved hosts</strong>
                  <span>
                    Save hosts in the Address Book, or save a password when
                    connecting, and they appear here.
                  </span>
                </div>
              ) : (
                renderHostEntries(savedHostEntries)
              )
            ) : tab === "recent" ? (
              recentHostEntries.length === 0 && nearbyHostEntries.length === 0 ? (
                <div className="empty-state">
                  <History size={24} />
                  <strong>
                    {scanning ? "Looking for devices…" : "No recent hosts"}
                  </strong>
                  <span>
                    Hosts you connect to and devices on your LAN appear here.
                  </span>
                </div>
              ) : (
                <>
                  {recentHostEntries.length > 0 && (
                    <div>
                      <h4 className="device-group-title">
                        Recent
                        <span className="device-group-count">
                          {recentHostEntries.length}
                        </span>
                      </h4>
                      {renderHostEntries(recentHostEntries)}
                    </div>
                  )}
                  {nearbyHostEntries.length > 0 && (
                    <div>
                      <h4 className="device-group-title">
                        On your network
                        <span className="device-group-count">
                          {nearbyHostEntries.length}
                        </span>
                      </h4>
                      {renderHostEntries(nearbyHostEntries)}
                    </div>
                  )}
                </>
              )
            ) : remoteUpdateEnabled ? (
              relayDevicesError && relayHostEntries.length === 0 ? (
                <div className="empty-state">
                  <Globe size={24} />
                  <strong>Relay list unavailable</strong>
                  <span>{relayDevicesError}</span>
                </div>
              ) : relayHostEntries.length === 0 ? (
                <div className="empty-state">
                  <Globe size={24} />
                  <strong>
                    {relayDevicesLoading
                      ? "Checking the relay…"
                      : "No other devices online"}
                  </strong>
                  <span>
                    {config.relayUrl.trim()
                      ? "Start remote control on another device that uses this relay."
                      : "No relay server configured. Add one in Settings › Network."}
                  </span>
                </div>
              ) : (
                <>
                  {renderHostEntries(relayHostEntries)}
                  {relayDevicesError && (
                    <p className="peer-hint">
                      Relay list unavailable: {relayDevicesError}
                    </p>
                  )}
                </>
              )
            ) : null}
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

      {restartMenu && (
        <ContextMenu
          position={{ x: restartMenu.x, y: restartMenu.y }}
          onClose={() => setRestartMenu(null)}
          items={[
            {
              label: "Open CLI",
              icon: <Terminal size={14} />,
              onSelect: () => openHostEntry(restartMenu.entry, false, "cli"),
            },
            {
              label: "Open files",
              icon: <FolderOpen size={14} />,
              onSelect: () => openHostEntry(restartMenu.entry, false, "files"),
            },
            {
              label: "Copy device ID",
              icon: <Copy size={14} />,
              disabled: !restartMenu.hostId,
              onSelect: () => void copyDeviceId(restartMenu.hostId),
            },
            {
              label: updatingRelayHosts.has(restartMenu.hostId)
                ? "Updating host…"
                : "Update host now",
              icon: <RefreshCw size={14} />,
              disabled:
                !restartMenu.entry.online ||
                updatingRelayHosts.has(restartMenu.hostId),
              onSelect: () => void updateHostEntry(restartMenu.entry),
            },
            {
              label: "Install Windows updates",
              icon: <RefreshCw size={14} />,
              danger: true,
              disabled: !restartMenu.entry.online,
              onSelect: () =>
                onWindowsUpdate({
                  target: restartMenu.target,
                  hostname: restartMenu.hostname,
                  hostId: restartMenu.hostId,
                }),
            },
            {
              label: "Forget saved password",
              icon: <Trash2 size={14} />,
              danger: true,
              disabled: !restartMenu.entry.saved,
              onSelect: () => void onForgetPassword(restartMenu.hostId),
            },
            {
              label: "Restart machine",
              icon: <RotateCcw size={14} />,
              danger: true,
              onSelect: () =>
                onRestartMachine({
                  target: restartMenu.target,
                  hostname: restartMenu.hostname,
                  hostId: restartMenu.hostId,
                }),
            },
          ]}
        />
      )}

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
