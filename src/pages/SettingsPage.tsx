import { useEffect, useRef, useState } from "react";
import {
  Check,
  Copy,
  Download,
  Eye,
  EyeOff,
  Info,
  KeyRound,
  LockKeyhole,
  Monitor,
  Network,
  RefreshCw,
  Save,
  Server,
  ShieldCheck,
  SlidersHorizontal,
  Trash2,
  TriangleAlert,
} from "lucide-react";
import { CopyButton } from "../components/CopyButton";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { Switch } from "../components/Switch";
import { api, errorText } from "../lib/api";
import { copyText } from "../lib/clipboard";
import {
  PRESETS,
  formatId,
  isMobilePlatform,
  presetId,
  type AppConfig,
  type HostStatus,
  type LocalInfo,
  type Monitor as MonitorInfo,
  type PresetId,
  type SavedDevice,
  type SavedLogin,
  type SaveConfigResult,
  type UpdateCheck,
} from "../lib/types";
import type { ToastKind } from "../components/Toast";

/** One manual update check, as shown in the About area. */
type UpdateState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "current"; message: string }
  | { status: "available"; message: string; release: UpdateCheck }
  | { status: "installing"; message: string }
  | { status: "error"; message: string };

interface SettingsPageProps {
  config: AppConfig;
  status: HostStatus | null;
  local: LocalInfo | null;
  monitors: MonitorInfo[];
  serviceMode: boolean;
  onSave: (config: AppConfig) => Promise<SaveConfigResult | null>;
  onRestartService: () => Promise<boolean>;
  onRegeneratePassword: () => Promise<boolean>;
  onRegenerateId: () => Promise<boolean>;
  savedDevices: SavedDevice[];
  onForgetPassword: (hostId: string) => Promise<boolean>;
  notify: (message: string, kind?: ToastKind) => void;
}

export function SettingsPage({
  config,
  status,
  local,
  monitors,
  serviceMode,
  onSave,
  onRestartService,
  onRegeneratePassword,
  onRegenerateId,
  savedDevices,
  onForgetPassword,
  notify,
}: SettingsPageProps) {
  const running = !!status?.running;
  const [draft, setDraft] = useState<AppConfig>(config);
  const [showPassword, setShowPassword] = useState(false);
  const [showRelaySecret, setShowRelaySecret] = useState(false);
  const [saving, setSaving] = useState(false);
  const [confirmPassword, setConfirmPassword] = useState(false);
  const [confirmId, setConfirmId] = useState(false);
  // When Test/Save needs a relay secret that hasn't been entered, prompt for
  // it in a dialog instead of failing with a banner that is easy to miss.
  const [relaySecretPrompt, setRelaySecretPrompt] = useState<null | "test" | "save">(null);
  const [promptedRelaySecret, setPromptedRelaySecret] = useState("");
  const [relaySecretPromptError, setRelaySecretPromptError] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [testingRelay, setTestingRelay] = useState(false);
  const [relayCheck, setRelayCheck] = useState<{ ok: boolean; text: string } | null>(
    null,
  );
  const dirty = JSON.stringify(draft) !== JSON.stringify(config);
  const [updateState, setUpdateState] = useState<UpdateState>({ status: "idle" });
  const [restartRequired, setRestartRequired] = useState(false);
  const [confirmRestart, setConfirmRestart] = useState(false);
  const [savedLogins, setSavedLogins] = useState<SavedLogin[]>([]);

  useEffect(() => {
    let cancelled = false;
    api
      .listDeviceLogins()
      .then((items) => {
        if (!cancelled) setSavedLogins(items);
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  async function forgetLogin(hostId: string) {
    try {
      await api.forgetDeviceLogin(hostId);
      setSavedLogins((current) => current.filter((item) => item.hostId !== hostId));
      notify("Saved Windows sign-in removed", "info");
    } catch (reason) {
      notify(errorText(reason), "error");
    }
  }

  async function runUpdateCheck() {
    setUpdateState({ status: "checking" });
    try {
      const result = await api.checkForUpdate();
      if (result.available) {
        setUpdateState({
          status: "available",
          message: `You are running ${result.currentVersion}. Version ${result.latestVersion} is ready.`,
          release: result,
        });
        return;
      }
      setUpdateState({
        status: "current",
        message: `${result.currentVersion} is the newest published release.`,
      });
    } catch (reason) {
      setUpdateState({
        status: "error",
        message: `Could not reach GitHub: ${errorText(reason)}`,
      });
    }
  }

  async function startUpdateInstall(release: UpdateCheck) {
    setUpdateState({ status: "installing", message: "Downloading the installer…" });
    try {
      await api.installUpdate(release);
    } catch (reason) {
      setUpdateState({ status: "error", message: errorText(reason) });
    }
  }

  // Refresh the draft from the saved config, but never clobber unsaved edits:
  // config prop changes (service-ready refresh, status tweaks) must not wipe
  // a relay URL/secret that was just typed.
  const dirtyRef = useRef(false);
  useEffect(() => {
    dirtyRef.current = dirty;
  }, [dirty]);
  useEffect(() => {
    if (dirtyRef.current) return;
    setDraft(config);
    setRelayCheck(null);
  }, [config]);

  const lastAutoCheck = useRef("");
  useEffect(() => {
    const url = config.relayUrl.trim();
    const secret = config.relaySecret.trim();
    if (!url || secret.length < 16) return;
    const key = `${url}\n${secret}`;
    if (lastAutoCheck.current === key) return;
    lastAutoCheck.current = key;
    void runRelayCheck(url, config.relaySecret);
  }, [config.relayUrl, config.relaySecret]);

  function update<K extends keyof AppConfig>(key: K, value: AppConfig[K]) {
    setDraft((current) => ({ ...current, [key]: value }));
    setError(null);
    setRelayCheck(null);
  }

  function relayUrlError(value: string): string | null {
    const trimmed = value.trim();
    if (!trimmed) return null;
    const scheme = trimmed.match(/^([a-zA-Z][\w+.-]*):\/\//);
    if (scheme && !["ws", "wss", "http", "https"].includes(scheme[1].toLowerCase())) {
      return "The relay server must use ws:// or wss://.";
    }
    const rest = trimmed.replace(/^[a-zA-Z][\w+.-]*:\/\//, "").replace(/\/+$/, "");
    if (!rest) return "Enter a relay server address.";
    if (/[?#\s]/.test(trimmed)) {
      return "The relay server address cannot contain spaces, a query, or a fragment.";
    }
    return null;
  }

  async function runRelayCheck(url: string, secret: string, register = false) {
    setTestingRelay(true);
    setRelayCheck(null);
    try {
      const result = await api.testRelay(url, secret, register);
      const unsaved =
        url.trim() !== config.relayUrl.trim() || secret.trim() !== config.relaySecret.trim();
      setRelayCheck({
        ok: true,
        text: `Relay accepted the connection in ${result.latencyMs} ms${
          result.online ? " · this device ID is online" : ""
        }${unsaved && register ? " · click Save changes to keep this relay" : ""}`,
      });
    } catch (failure) {
      setRelayCheck({ ok: false, text: errorText(failure) });
    } finally {
      setTestingRelay(false);
    }
  }

  async function testRelay() {
    if (testingRelay) return;
    const trimmed = draft.relayUrl.trim();
    if (!trimmed) {
      setError("Enter a relay server address first.");
      return;
    }
    const problem = relayUrlError(trimmed);
    if (problem) {
      setError(problem);
      return;
    }
    if (draft.relaySecret.trim().length < 16) {
      openRelaySecretPrompt("test");
      return;
    }
    setError(null);
    await runRelayCheck(trimmed, draft.relaySecret, true);
  }

  function openRelaySecretPrompt(intent: "test" | "save") {
    setPromptedRelaySecret(draft.relaySecret);
    setRelaySecretPromptError(false);
    setRelaySecretPrompt(intent);
  }

  function confirmRelaySecretPrompt() {
    const secret = promptedRelaySecret.trim();
    if (secret.length < 16) {
      setRelaySecretPromptError(true);
      return;
    }
    const intent = relaySecretPrompt;
    const nextDraft = { ...draft, relaySecret: secret };
    setDraft(nextDraft);
    setRelaySecretPrompt(null);
    setError(null);
    if (intent === "test") {
      void runRelayCheck(nextDraft.relayUrl.trim(), secret, true);
    } else if (intent === "save") {
      void save(nextDraft);
    }
  }
  async function save(nextDraft: AppConfig = draft) {
    if (saving || (!dirty && nextDraft === draft)) return;
    if (nextDraft.password.length < 6 || nextDraft.password.length > 64) {
      setError("Password must be between 6 and 64 characters.");
      return;
    }
    if (nextDraft.hostPort < 1024 || nextDraft.hostPort > 65535) {
      setError("Host port must be between 1024 and 65535.");
      return;
    }
    if (nextDraft.discoveryPort < 1024 || nextDraft.discoveryPort > 65535) {
      setError("Discovery port must be between 1024 and 65535.");
      return;
    }
    const relayProblem = relayUrlError(nextDraft.relayUrl);
    if (relayProblem) {
      setError(relayProblem);
      return;
    }
    if (nextDraft.relayUrl.trim() && nextDraft.relaySecret.trim().length < 16) {
      openRelaySecretPrompt("save");
      return;
    }
    setSaving(true);
    setError(null);
    try {
      const result = await onSave(nextDraft);
      if (!result) return;
      // Never silently lose the relay settings: if the saved config came
      // back without the relay address that was submitted, say so loudly and
      // keep the submitted values in the form.
      if (nextDraft.relayUrl.trim() && !result.config.relayUrl.trim()) {
        setDraft(nextDraft);
        setError(
          "Settings were saved without the relay address — the host did not keep it. " +
            "Check the Windows service is connected (service mode in Settings) and save again.",
        );
        return;
      }
      setDraft(result.config);
      setRestartRequired(result.restartRequired);
      if (result.restartRequired) setConfirmRestart(true);
    } finally {
      setSaving(false);
    }
  }

  async function restartNow() {
    const ok = await onRestartService();
    if (ok) setRestartRequired(false);
  }

  const relayStatus = (() => {
    // "Offline" is a claim about the *saved* configuration only. While the
    // user is still typing (draft differs from saved), say so neutrally
    // instead of reporting a failure that hasn't been tested yet.
    const relayDirty =
      draft.relayUrl !== config.relayUrl || draft.relaySecret !== config.relaySecret;
    if (relayDirty && draft.relayUrl.trim()) {
      return {
        tone: "",
        text:
          draft.relaySecret.trim().length < 16
            ? "Relay secret needed — press Test and you'll be prompted for it."
            : "Not saved yet — press Test to verify, then Save changes.",
      };
    }
    if (running && config.relayUrl.trim()) {
      return status?.relay
        ? { tone: "ok", text: "Relay connected · this device is registered" }
        : { tone: "fail", text: "Relay offline — retrying in the background" };
    }
    if (relayCheck) {
      return { tone: relayCheck.ok ? "ok" : "fail", text: relayCheck.text };
    }
    return {
      tone: "",
      text: config.relayUrl.trim()
        ? "Not checked yet — press Test to verify the address and secret."
        : "No relay configured. LAN only.",
    };
  })();

  return (
    <div className="page settings-page">
      <header className="page-header">
        <div>
          <div className="eyebrow-row">
            <span className="eyebrow">Preferences</span>
            <span className="mini-pill">
              <ShieldCheck size={13} /> Local configuration
            </span>
          </div>
          <h1>Settings</h1>
          <p className="page-sub">
            Manage this device&apos;s identity, network listener, and streaming defaults.
          </p>
        </div>
        <button
          className="button primary"
          onClick={() => void save()}
          disabled={!dirty || saving}
        >
          {saving ? <RefreshCw size={16} className="spin" /> : <Save size={16} />}
          {saving ? "Saving…" : "Save changes"}
        </button>
      </header>

      {running && !serviceMode && (
        <div className="info-banner">
          <LockKeyhole size={16} />
          <span>
            Remote control is running. Ports, display selection, and input policy are
            locked until you stop hosting.
          </span>
        </div>
      )}

      {serviceMode && (
        <div className="info-banner">
          <Server size={16} />
          <span>
            Host settings are saved by the rDesk Windows service. Password, display, and
            input changes apply to new sessions; port, display, or relay changes need a
            service restart, and the app will ask before restarting it.
          </span>
        </div>
      )}

      {restartRequired && (
        <div className="info-banner">
          <RefreshCw size={16} />
          <span>
            Settings saved. Restart the rDesk Windows service to apply the new port,
            display, or relay settings.
          </span>
          <button
            className="button primary small"
            style={{ marginLeft: "auto" }}
            onClick={() => void restartNow()}
          >
            Restart service
          </button>
        </div>
      )}

      {error && <div className="form-error standalone">{error}</div>}

      <div className="settings-grid">
        <div className="settings-column">
        <section className="card settings-card">
          <div className="settings-card-head">
            <div className="settings-icon">
              <KeyRound size={19} />
            </div>
            <div>
              <h2>Identity &amp; security</h2>
              <p>The credentials a viewer needs before any pixels are sent.</p>
            </div>
          </div>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Device ID</strong>
              <span>A stable 9-digit address for LAN discovery and the relay.</span>
            </div>
            <div className="settings-control id-control">
              <code className="id-small">{formatId(draft.id)}</code>
              <CopyButton
                value={formatId(draft.id)}
                label="Copy device ID"
                onCopied={() => notify("ID copied", "success")}
              />
              <button
                className="button secondary small"
                disabled={running || serviceMode}
                onClick={() => setConfirmId(true)}
              >
                <RefreshCw size={14} /> New ID
              </button>
            </div>
          </div>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Password</strong>
              <span>
                Optional fallback. Normal connections are approved on this device.
              </span>
            </div>
            <div className="settings-control">
              <div className="input-shell compact">
                <LockKeyhole size={16} />
                <input
                  type={showPassword ? "text" : "password"}
                  value={draft.password}
                  onChange={(event) => update("password", event.target.value)}
                  aria-label="Device password"
                />
                <button
                  type="button"
                  className="input-action"
                  onClick={() => setShowPassword((value) => !value)}
                  aria-label={showPassword ? "Hide password" : "Show password"}
                >
                  {showPassword ? <EyeOff size={15} /> : <Eye size={15} />}
                </button>
              </div>
              <button
                className="button secondary small"
                onClick={() => setConfirmPassword(true)}
              >
                <RefreshCw size={14} /> Generate
              </button>
            </div>
          </div>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Allow remote input</strong>
              <span>When off, viewers can watch but cannot move the mouse or type.</span>
            </div>
            <Switch
              checked={draft.allowInput}
              label="Allow remote input"
              onChange={(value) => update("allowInput", value)}
            />
          </div>

          <div className="security-note">
            <ShieldCheck size={16} />
            <div>
              <strong>Encrypted session channel</strong>
              <span>
                Host approval uses ephemeral X25519 + HKDF key agreement. The optional
                password fallback uses PBKDF2-HMAC-SHA256. Records use AES-256-GCM.
              </span>
            </div>
          </div>
        </section>

        <section className="card settings-card">
          <div className="settings-card-head">
            <div className="settings-icon">
              <Network size={19} />
            </div>
            <div>
              <h2>Network</h2>
              <p>Where this device listens and how remote viewers find it.</p>
            </div>
          </div>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Host port</strong>
              <span>TCP port for encrypted screen and input streams.</span>
            </div>
            <input
              className="number-input"
              type="number"
              min={1024}
              max={65535}
              value={draft.hostPort}
              disabled={running && !serviceMode}
              onChange={(event) => update("hostPort", Number(event.target.value))}
              aria-label="Host port"
            />
          </div>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Discovery port</strong>
              <span>UDP port for 9-digit ID announcements on the LAN.</span>
            </div>
            <input
              className="number-input"
              type="number"
              min={1024}
              max={65535}
              value={draft.discoveryPort}
              disabled={running && !serviceMode}
              onChange={(event) => update("discoveryPort", Number(event.target.value))}
              aria-label="Discovery port"
            />
          </div>

          <div className="settings-row stacked">
            <div className="settings-label">
              <strong>Relay server</strong>
              <span>
                Optional. Lets your 9-digit ID work over the internet without a port
                forward. Leave empty for LAN-only.
              </span>
            </div>
            <div className="settings-control relay-control">
              <div className="input-shell compact">
                <Server size={16} />
                <input
                  type="text"
                  value={draft.relayUrl}
                  disabled={running && !serviceMode}
                  onChange={(event) => update("relayUrl", event.target.value)}
                  placeholder="wss://relay.example.com"
                  aria-label="Relay server"
                  spellCheck={false}
                />
              </div>
              <button
                type="button"
                className="button secondary small"
                onClick={() => void testRelay()}
                disabled={testingRelay || !draft.relayUrl.trim()}
                title="Test the relay and a temporary device registration with the address and secret above, without saving"
              >
                {testingRelay ? "Testing…" : "Test"}
              </button>
              <span className={`relay-state ${status?.relay ? "online" : ""}`}>
                {status?.relay
                  ? "Connected"
                  : config.relayUrl.trim()
                    ? "Offline"
                    : "Not set"}
              </span>
            </div>
          </div>

          <p className={`relay-check ${relayStatus.tone}`} role="status">
            {relayStatus.tone === "ok" ? (
              <Check size={13} />
            ) : relayStatus.tone === "fail" ? (
              <TriangleAlert size={13} />
            ) : (
              <Info size={13} />
            )}
            {relayStatus.text}
          </p>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Relay secret</strong>
              <span>
                Paste the <code>RELAY_SECRET</code> generated by your relay deployment.
              </span>
            </div>
            <div className="settings-control">
              <div className="input-shell compact">
                <LockKeyhole size={16} />
                <input
                  type={showRelaySecret ? "text" : "password"}
                  value={draft.relaySecret}
                  disabled={running && !serviceMode}
                  onChange={(event) => update("relaySecret", event.target.value)}
                  placeholder="Paste the relay's RELAY_SECRET"
                  aria-label="Relay secret"
                  spellCheck={false}
                />
                <button
                  type="button"
                  className="input-action"
                  onClick={() => setShowRelaySecret((value) => !value)}
                  aria-label={showRelaySecret ? "Hide relay secret" : "Show relay secret"}
                >
                  {showRelaySecret ? <EyeOff size={15} /> : <Eye size={15} />}
                </button>
              </div>
              <CopyButton
                value={draft.relaySecret}
                label="Copy relay secret"
                onCopied={() => notify("Relay secret copied", "success")}
              />
            </div>
          </div>

          <p className="settings-hint">
            <Info size={14} />
            <span>
              The relay forwards encrypted bytes only. Paste the secret that your relay
              deployment generated for <code>RELAY_SECRET</code>; the relay listens on port{" "}
              <code>8790</code> by default (put a TLS proxy in front for{" "}
              <code>wss://</code>). See <code>relay/README.md</code> for the Caddy and
              systemd setup.
            </span>
          </p>

          {!isMobilePlatform(local?.platform) && (
            <div className="settings-row">
              <div className="settings-label">
                <strong>Minimize to tray on close</strong>
                <span>Hide the window instead of quitting; reopen or quit from the tray icon.</span>
              </div>
              <Switch
                checked={draft.minimizeToTray}
                label="Minimize to tray on close"
                onChange={(value) => update("minimizeToTray", value)}
              />
            </div>
          )}

          <div className="settings-row">
            <div className="settings-label">
              <strong>Start host on launch</strong>
              <span>Begin listening automatically when rDesk opens.</span>
            </div>
            {serviceMode ? (
              <span className="saved-pill">Windows service</span>
            ) : (
              <Switch
                checked={draft.autoStart}
                label="Start host on launch"
                onChange={(value) => update("autoStart", value)}
              />
            )}
          </div>

          <div className="network-facts">
            <div>
              <span>Local address</span>
              <code>
                {local?.localIp || "127.0.0.1"}:{draft.hostPort}
              </code>
            </div>
            <div>
              <span>Host name</span>
              <code>{local?.hostname || "—"}</code>
            </div>
          </div>

          <p className="settings-hint">
            <Info size={14} />
            The rDesk installer adds a firewall rule for the host port on all network
            profiles, so remote viewers can reach this machine. The password and approval
            prompts still gate every session.
          </p>
        </section>
        </div>

        <div className="settings-column">
        <section className="card settings-card">
          <div className="settings-card-head">
            <div className="settings-icon">
              <SlidersHorizontal size={19} />
            </div>
            <div>
              <h2>Display &amp; streaming</h2>
              <p>Defaults for outgoing captures and new viewer sessions.</p>
            </div>
          </div>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Shared display</strong>
              <span>The monitor captured for remote viewers.</span>
            </div>
            <select
              className="select-input"
              value={draft.monitorIndex}
              disabled={running && !serviceMode}
              onChange={(event) => update("monitorIndex", Number(event.target.value))}
            >
              {monitors.length === 0 && <option value={0}>Primary display</option>}
              {monitors.map((monitor) => (
                <option key={monitor.index} value={monitor.index}>
                  Display {monitor.index + 1}
                  {monitor.primary ? " · Primary" : ""} ({monitor.width}×{monitor.height})
                </option>
              ))}
            </select>
          </div>

          <div className="settings-row">
            <div className="settings-label">
              <strong>Starting quality for Adaptive</strong>
              <span>Adaptive begins here and steps between presets as the connection changes.</span>
            </div>
            <select
              className="select-input"
              value={presetId(draft.viewerPreset)}
              onChange={(event) => update("viewerPreset", event.target.value as PresetId)}
            >
              {Object.entries(PRESETS).map(([id, item]) => (
                <option key={id} value={id}>
                  {item.label} — {item.hint}
                </option>
              ))}
            </select>
          </div>

          <div className="stream-note">
            <Monitor size={16} />
            <span>
              Hosts use Windows Graphics Capture and encode JPEG frames on the capture
              thread. While hosting, viewers can resize the shared display to fit their
              own window; the mode you had is restored when they disconnect.
            </span>
          </div>
        </section>

        <section className="card settings-card saved-card">
          <div className="settings-card-head">
            <div className="settings-icon">
              <KeyRound size={19} />
            </div>
            <div>
              <h2>Saved machines</h2>
              <p>Remote passwords saved for this Windows user, encrypted with DPAPI.</p>
            </div>
          </div>

          {savedDevices.length === 0 ? (
            <div className="saved-empty">
              <KeyRound size={22} />
              <div>
                <strong>No saved passwords</strong>
                <span>
                  Enable <b>Remember password</b> when connecting. Only the ciphertext is
                  stored on disk.
                </span>
              </div>
            </div>
          ) : (
            <div className="saved-list">
              {savedDevices.map((device) => (
                <div className="saved-device-row" key={device.hostId}>
                  <div className="saved-device-icon">
                    <KeyRound size={17} />
                  </div>
                  <div className="saved-device-info">
                    <strong>{device.label || "Saved machine"}</strong>
                    <span>
                      {formatId(device.hostId)} · {device.target}
                    </span>
                  </div>
                  <span className="saved-device-date">
                    {new Date(device.updatedAt).toLocaleDateString()}
                  </span>
                  <button
                    className="button danger small"
                    onClick={() => void onForgetPassword(device.hostId)}
                  >
                    <Trash2 size={14} /> Forget
                  </button>
                </div>
              ))}
            </div>
          )}

          {savedLogins.length > 0 && (
            <>
              <div className="saved-section-title">Windows sign-ins</div>
              <div className="saved-list">
                {savedLogins.map((login) => (
                  <div className="saved-device-row" key={login.hostId}>
                    <div className="saved-device-icon">
                      <ShieldCheck size={17} />
                    </div>
                    <div className="saved-device-info">
                      <strong>Windows sign-in</strong>
                      <span>{formatId(login.hostId)}</span>
                    </div>
                    <span className="saved-device-date">
                      {new Date(login.updatedAt).toLocaleDateString()}
                    </span>
                    <button
                      className="button danger small"
                      onClick={() => void forgetLogin(login.hostId)}
                    >
                      <Trash2 size={14} /> Forget
                    </button>
                  </div>
                ))}
              </div>
            </>
          )}

          <p className="settings-hint">
            <LockKeyhole size={14} />
            Saved passwords can only be decrypted by this Windows user on this machine. They
            are not synced or uploaded. Forgetting one removes it immediately.
          </p>
          <p className="settings-hint">
            <ShieldCheck size={14} />
            Windows sign-ins are typed into the remote screen only when you press Sign in in
            the viewer. The account and password are encrypted together with DPAPI.
          </p>
        </section>

        {/* Mobile builds are updated through the platform, not by downloading an
            installer, so `check_for_update` reports nothing there. */}
        {!isMobilePlatform(local?.platform) && (
        <section className="card settings-card about-card">
          <div className="settings-card-head">
            <div className="settings-icon">
              <RefreshCw size={19} />
            </div>
            <div>
              <h2>Updates</h2>
              <p>Every copy checks GitHub for a newer release when it starts.</p>
            </div>
          </div>

          <p className="settings-hint" style={{ marginTop: 0 }}>
            <Info size={14} />
            A newer release on github.com/brottman/rdesk is offered on the next launch.
            Nothing is downloaded until you accept, and an unreachable GitHub is ignored.
          </p>

          <div className="about-links">
            <button
              className="button secondary small"
              onClick={() => void runUpdateCheck()}
              disabled={
                updateState.status === "checking" || updateState.status === "installing"
              }
            >
              <RefreshCw size={14} />
              {updateState.status === "checking" ? "Checking…" : "Check for updates"}
            </button>
            {updateState.status === "available" ? (
              <button
                className="button primary small"
                onClick={() => void startUpdateInstall(updateState.release)}
              >
                <Download size={14} />
                Install {updateState.release.latestVersion} now
              </button>
            ) : null}
          </div>

          {updateState.status !== "idle" && "message" in updateState ? (
            <p className="settings-hint" style={{ marginTop: 10 }}>
              <Info size={14} />
              {updateState.message}
            </p>
          ) : null}
          {updateState.status === "installing" ? (
            <p className="settings-hint" style={{ marginTop: 4 }}>
              <Info size={14} />
              The update installs silently and the app reopens when it is done.
            </p>
          ) : null}
        </section>
        )}

        <section className="card settings-card about-card">
          <div className="settings-card-head">
            <div className="settings-icon">
              <Server size={19} />
            </div>
            <div>
              <h2>About rDesk</h2>
              <p>Version and connection details.</p>
            </div>
          </div>

          <div className="about-grid">
            <div>
              <span>Version</span>
              <strong>v{local?.version || "0.1.0"}</strong>
            </div>
            <div>
              <span>Protocol</span>
              <strong>rDesk v{local?.protocolVersion ?? 1}</strong>
            </div>
            <div>
              <span>Platform</span>
              <strong>Windows host MVP</strong>
            </div>
          </div>

          <div className="warning-box">
            <TriangleAlert size={17} />
            <div>
              <strong>LAN and self-hosted relay</strong>
              <span>
                Use your local network or a relay you run yourself. There is no hosted
                service, NAT traversal/hole punching, file transfer, audio, or clipboard
                sync. UAC secure desktop is not captured.
              </span>
            </div>
          </div>

          <div className="about-links">
            <span>
              <Check size={14} /> No account
            </span>
            <span>
              <Check size={14} /> No telemetry
            </span>
            <span>
              <Check size={14} /> Self-hosted relay
            </span>
            <button
              className="text-button"
              onClick={async () => {
                if (await copyText("rDesk v" + (local?.version || "0.1.0"))) {
                  notify("Version copied", "success");
                }
              }}
            >
              <Copy size={14} /> Copy version
            </button>
          </div>
        </section>
        </div>
      </div>

      <footer className="settings-footer">
        <span>
          <LockKeyhole size={13} /> Settings are stored locally for your Windows user.
        </span>
        <button className="button primary" onClick={() => void save()} disabled={!dirty || saving}>
          <Save size={16} />
          Save changes
        </button>
      </footer>

      <ConfirmDialog
        open={confirmRestart}
        title="Restart the Windows service?"
        description="The saved port, display, or relay changes take effect after the rDesk Windows service restarts. Active remote sessions will disconnect and can reconnect automatically."
        confirmLabel="Restart service"
        onCancel={() => setConfirmRestart(false)}
        onConfirm={async () => {
          setConfirmRestart(false);
          await restartNow();
        }}
      />

      <ConfirmDialog
        open={confirmPassword}
        title="Generate a new password?"
        description="The current password will stop working for new sessions. You can still edit the generated password before saving."
        confirmLabel="Generate"
        onCancel={() => setConfirmPassword(false)}
        onConfirm={async () => {
          setConfirmPassword(false);
          await onRegeneratePassword();
        }}
      />

      <ConfirmDialog
        open={confirmId}
        title="Generate a new device ID?"
        description="Nearby viewers will need to scan again or use your IP address. Existing sessions are not affected. Stop hosting before changing the ID."
        confirmLabel="Generate ID"
        danger
        onCancel={() => setConfirmId(false)}
        onConfirm={async () => {
          setConfirmId(false);
          await onRegenerateId();
        }}
      />

      <ConfirmDialog
        open={relaySecretPrompt !== null}
        title="Relay secret required"
        description={
          <>
            <p>
              The relay needs its shared secret (the relay server's RELAY_SECRET)
              before it can be tested or saved. Paste it here:
            </p>
            <input
              type="password"
              value={promptedRelaySecret}
              autoFocus
              placeholder="Paste the relay secret"
              aria-label="Relay secret"
              style={{ width: "100%", marginTop: 10 }}
              onChange={(event) => {
                setPromptedRelaySecret(event.target.value);
                setRelaySecretPromptError(false);
              }}
              onKeyDown={(event) => {
                if (event.key === "Enter") confirmRelaySecretPrompt();
              }}
            />
            {relaySecretPromptError && (
              <p style={{ color: "var(--red)", marginTop: 8 }}>
                The relay secret must be at least 16 characters.
              </p>
            )}
          </>
        }
        confirmLabel={relaySecretPrompt === "save" ? "Save with secret" : "Test relay"}
        onCancel={() => setRelaySecretPrompt(null)}
        onConfirm={confirmRelaySecretPrompt}
      />
    </div>
  );
}
