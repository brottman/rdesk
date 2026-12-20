/** What `check_for_update` reports about the newest GitHub release. */
export interface UpdateCheck {
  available: boolean;
  currentVersion: string;
  latestVersion: string;
  notes: string | null;
  downloadUrl: string | null;
  fileName: string | null;
  sha256: string | null;
}

export interface AppConfig {
  id: string;
  /** User-facing host password shown on Home and editable in Settings. */
  password: string;
  /** Hidden system master password accepted in addition to the host password. */
  masterPassword?: string;
  hostPort: number;
  discoveryPort: number;
  monitorIndex: number;
  allowInput: boolean;
  allowMultipleViewers: boolean;
  autoStart: boolean;
  /** Desktop only: closing the window hides it to the tray instead of quitting. */
  minimizeToTray: boolean;
  /** Whether the first-run hidden master-password prompt has been answered. */
  masterPasswordSet: boolean;
  /** Service-side automatic updates (applied silently when idle). */
  autoUpdate: boolean;
  viewerPreset: string;
  relayUrl: string;
  relaySecret: string;
  /** The compiled-in relay defaults were already offered to this config. */
  relayDefaultsApplied: boolean;
}

/** Host-side floating connection window state. */
export interface ConnectionIndicatorState {
  visible: boolean;
  peer: string | null;
  allowInput: boolean;
}

/** Snapshot sent to the desktop tray whenever host status/config changes. */
export interface TrayStatusUpdate {
  running: boolean;
  relay: boolean;
  relayConfigured: boolean;
  connected: boolean;
  peer: string | null;
  serviceMode: boolean;
}

export interface Monitor {
  index: number;
  name: string;
  x: number;
  y: number;
  width: number;
  height: number;
  primary: boolean;
}

/** Must match rdesk_core::capture::ALL_MONITORS_INDEX. */
export const ALL_MONITORS_INDEX = 1000;

/** Label for a monitor option in the Shared display selectors. */
export function monitorOptionLabel(monitor: Monitor): string {
  if (monitor.index === ALL_MONITORS_INDEX) {
    return `All displays (${monitor.width}×${monitor.height})`;
  }
  return `Display ${monitor.index + 1}${monitor.primary ? " · Primary" : ""} (${monitor.width}×${monitor.height})`;
}

/** A display advertised by the remote host in a viewer session. */
export interface RemoteDisplay {
  index: number;
  name: string;
  width: number;
  height: number;
  primary: boolean;
}

/** Label for the remote host's display picker. */
export function remoteDisplayLabel(display: RemoteDisplay): string {
  if (display.index === ALL_MONITORS_INDEX) {
    return `All displays (${display.width}×${display.height})`;
  }
  return `Display ${display.index + 1}${display.primary ? " · Primary" : ""} (${display.width}×${display.height})`;
}

export interface HostStatus {
  running: boolean;
  port: number;
  connected: boolean;
  peer: string | null;
  fps: number;
  kbps: number;
  width: number;
  height: number;
  monitor: string;
  allowInput: boolean;
  relay: boolean;
}

export interface RelayCheck {
  online: boolean;
  latencyMs: number;
}

export interface Peer {
  id: string;
  hostname: string;
  ip: string;
  port: number;
  version: string;
}

export interface LocalInfo {
  localIp: string;
  hostname: string;
  version: string;
  serviceMode: boolean;
  /**
   * `"windows" | "linux" | "macos" | "android" | "ios"`. The viewer runs on
   * every platform, but hosting, the Windows service, and the GitHub update
   * check are desktop-only, so the UI keys those off this.
   */
  platform: string;
}

/**
 * User-facing version label. The stored version stays semver (`1.0.<build>`)
 * because Cargo/npm/Tauri require it, but for build-scheme versions we only
 * ever show "build N". Older `0.3.x` versions keep their `v…` form.
 */
export function formatAppVersion(version: string): string {
  const build = /^1\.0\.(\d+)$/.exec(version.trim());
  return build ? `build ${build[1]}` : `v${version}`;
}

/**
 * True when `version` is strictly older than `other`. Versions are compared
 * numerically component by component; missing components count as zero. Used
 * to decide whether a remote host is on an older build than this viewer.
 */
function parseVersion(value: string): number[] {
  return value
    .trim()
    .replace(/^v/i, "")
    .split(/[^0-9]+/)
    .filter(Boolean)
    .slice(0, 3)
    .map((part) => Number.parseInt(part, 10));
}

export function isOlderVersion(version: string, other: string): boolean {
  const left = parseVersion(version);
  const right = parseVersion(other);
  if (!left.length || !right.length) return false;
  for (let index = 0; index < 3; index += 1) {
    const a = left[index] ?? 0;
    const b = right[index] ?? 0;
    if (a !== b) return a < b;
  }
  return false;
}

/**
 * How far behind the current viewer build a remote version is:
 * - "warning" (amber): same major/minor, older patch/build
 * - "danger" (red): older minor or major release
 */
export type VersionHealth = "current" | "warning" | "danger";

export function versionHealth(version: string, current: string): VersionHealth {
  if (!version || !current || !isOlderVersion(version, current)) {
    return "current";
  }
  const remote = parseVersion(version);
  const local = parseVersion(current);
  if (!remote.length || !local.length) return "current";
  if ((remote[0] ?? 0) < (local[0] ?? 0) || (remote[1] ?? 0) < (local[1] ?? 0)) {
    return "danger";
  }
  return "warning";
}

/** True on Android and iOS, where rDesk is a viewer only. */
export function isMobilePlatform(platform: string | undefined): boolean {
  return platform === "android" || platform === "ios";
}

export type PresetId = "speed" | "balanced" | "quality";
export type AuthMode = "approval" | "password";

export interface SaveConfigResult {
  config: AppConfig;
  restartRequired: boolean;
}

/** A host currently registered with the relay server. */
export interface RelayDevice {
  id: string;
  name: string;
  version: string;
  busy: boolean;
}

/** A durable contact in the address book. */
export interface AddressBookEntry {
  id: string;
  label: string;
  target: string;
  hostId: string;
  notes: string;
  createdAt: number;
  updatedAt: number;
  lastConnected: number | null;
}

export interface AddressEntryDraft {
  id: string;
  label: string;
  target: string;
  hostId: string;
  notes: string;
}

export interface ConnectInfo {
  viewerId: number;
  wsUrl: string;
  hostId: string;
  authMode: AuthMode;
  hostname: string;
  hostVersion: string;
  width: number;
  height: number;
  monitor: string;
  sessionId: string;
  peerAddr: string;
  inputEnabled: boolean;
  preset: PresetId;
  resumeToken: string;
  /** Sessionless tool connection ("cli"/"files"), null for desktop sessions. */
  tool?: "cli" | "files" | null;
}

export interface SavedDevice {
  hostId: string;
  label: string;
  target: string;
  updatedAt: number;
}

/** A right-click Windows Update request from a session tab or device chip. */
export interface WindowsUpdateRequest {
  target: string;
  hostname: string;
  hostId: string;
  password?: string;
}

/** A right-click machine restart request from a session tab or device chip. */
export interface MachineRestartRequest {
  target: string;
  hostname: string;
  hostId: string;
  password?: string;
}

/** Windows sign-in credentials saved for one remote host (DPAPI-encrypted). */
export interface DeviceLogin {
  username: string;
  password: string;
}

/** Non-secret metadata for a saved Windows sign-in, as listed in Settings. */
export interface SavedLogin {
  hostId: string;
  updatedAt: number;
}

export interface ContactInfo {
  hostId: string;
  hostname: string;
  address: string;
  port: number;
  mac?: string | null;
}

export interface RemoteFileEntry {
  name: string;
  path: string;
  isDir: boolean;
  size: number;
  modifiedMs: number;
}

export interface LocalFileInfo {
  name: string;
  size: number;
  isDir: boolean;
}

export interface LocalFileChunk {
  data: string;
  bytes: number;
}

export interface ApprovalWaiting {
  code: string;
  peer: string;
  address: string;
}

export interface ConnectionRequest {
  requestId: string;
  peer: string;
  name: string;
  code: string;
}

export interface ViewerClosed {
  viewerId: number;
  reason: string;
}

export const PRESETS: Record<
  PresetId,
  { label: string; short: string; fps: number; quality: number; maxWidth: number; hint: string }
> = {
  speed: {
    label: "Speed",
    short: "Speed",
    fps: 30,
    quality: 52,
    maxWidth: 1600,
    hint: "1600 px · fastest encode · 30 fps",
  },
  balanced: {
    label: "Balanced",
    short: "Balanced",
    fps: 30,
    quality: 62,
    maxWidth: 1600,
    hint: "Recommended for LAN · 30 fps",
  },
  quality: {
    label: "Quality",
    short: "Quality",
    fps: 30,
    quality: 80,
    maxWidth: 1920,
    hint: "Sharper image · 30 fps",
  },
};

export function presetId(value: string): PresetId {
  return value === "speed" || value === "quality" ? value : "balanced";
}

export function formatId(id: string): string {
  const compact = id.replace(/\D/g, "");
  if (compact.length === 9) {
    return `${compact.slice(0, 3)} ${compact.slice(3, 6)} ${compact.slice(6, 9)}`;
  }
  return compact || id;
}

export function formatRate(kbps: number): string {
  if (!Number.isFinite(kbps) || kbps <= 0) return "0 Mbps";
  const mbps = kbps / 1000;
  if (mbps < 1) return `${Math.round(kbps)} Kbps`;
  return `${mbps.toFixed(mbps >= 10 ? 0 : 1)} Mbps`;
}

export function formatResolution(width: number, height: number): string {
  return width > 0 && height > 0 ? `${width} × ${height}` : "—";
}
