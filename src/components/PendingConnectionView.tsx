import { useEffect, useRef, useState } from "react";
import {
  ArrowRight,
  Eye,
  EyeOff,
  KeyRound,
  Loader2,
  LockKeyhole,
  Monitor,
  Power,
  X,
} from "lucide-react";
import { Switch } from "./Switch";
import { isValidMac } from "../lib/wol";
import {
  PRESETS,
  formatAppVersion,
  formatId,
  versionHealth,
  type ApprovalWaiting,
  type AuthMode,
  type PresetId,
} from "../lib/types";

export interface PendingSession {
  /** Negative temporary id until the host assigns a viewer id. */
  id: number;
  target: string;
  hostname: string;
  hostId: string;
  /** Host rDesk version when already known (relay list), else filled on connect. */
  version: string;
  address: string;
  preset: PresetId;
  password: string;
  remember: boolean;
  mode: AuthMode;
  phase: "contacting" | "password" | "connecting" | "error" | "waking";
  error: string | null;
  /** Wake-on-LAN MAC for an unreachable local host. */
  mac: string;
  /** The current password came from the saved-device vault. */
  saved: boolean;
  /** Open the remote CLI as soon as this connection becomes live. */
  openTerminal?: boolean;
  /** Open remote files as soon as this connection becomes live. */
  openFiles?: boolean;
  /** Sessionless tool connection to create ("cli" or "files"). */
  tool?: "cli" | "files";
}

export function PendingConnectionView({
  pending,
  approvalWaiting,
  onChangePassword,
  onToggleRemember,
  onChangeMac,
  onWake,
  onConnect,
  onSendProof,
  onRetryContact,
  onClose,
  viewerVersion = "",
}: {
  pending: PendingSession;
  approvalWaiting: ApprovalWaiting | null;
  onChangePassword: (password: string) => void;
  onToggleRemember: (remember: boolean) => void;
  onChangeMac: (mac: string) => void;
  onWake: (mac: string) => void;
  onConnect: (password: string, mode: AuthMode) => void;
  onSendProof: (password: string) => void;
  onRetryContact: () => void;
  onClose: () => void;
  /** Local app version, used to flag an out-of-date host. */
  viewerVersion?: string;
}) {
  const [showPassword, setShowPassword] = useState(false);
  const passwordRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (pending.phase === "password") {
      window.setTimeout(() => passwordRef.current?.focus(), 50);
    }
  }, [pending.phase]);

  const contacting = pending.phase === "contacting";
  const waking = pending.phase === "waking";
  const connecting = pending.phase === "connecting";
  const waitingApproval = connecting && pending.mode === "approval";
  const canEnterPassword =
    pending.phase === "password" ||
    pending.phase === "error" ||
    waitingApproval;
  const idLabel =
    pending.hostId && /^\d{9}$/.test(pending.hostId)
      ? formatId(pending.hostId)
      : pending.hostId || "—";

  function submitConnect() {
    if (pending.password) {
      onConnect(pending.password, "password");
    } else {
      onConnect("", "approval");
    }
  }

  return (
    <div className="pending-session">
      <div className="pending-card">
        <div className="pending-head">
          <span className="pending-icon">
            <Monitor size={20} />
          </span>
          <div className="pending-title">
            <span className="eyebrow">Connecting</span>
            <h2>{pending.hostname || pending.target}</h2>
          </div>
          <button
            type="button"
            className="icon-button ghost"
            onClick={onClose}
            aria-label="Close connection"
            title="Close"
          >
            <X size={18} />
          </button>
        </div>

        <dl className="pending-facts">
          <div>
            <dt>Device</dt>
            <dd>{pending.hostname || "Resolving…"}</dd>
          </div>
          <div>
            <dt>Device ID</dt>
            <dd>{idLabel}</dd>
          </div>
          <div>
            <dt>Target</dt>
            <dd>{pending.target}</dd>
          </div>
          <div>
            <dt>Address</dt>
            <dd>{pending.address || "Resolving…"}</dd>
          </div>
          <div>
            <dt>Version</dt>
            <dd>
              {pending.version ? (
                <span
                  className={
                    versionHealth(pending.version, viewerVersion) === "current"
                      ? undefined
                      : `version-${versionHealth(pending.version, viewerVersion)}`
                  }
                  title={
                    versionHealth(pending.version, viewerVersion) === "danger"
                      ? "Host is on a significantly older release"
                      : versionHealth(pending.version, viewerVersion) === "warning"
                        ? "Host is on an older release"
                        : undefined
                  }
                >
                  {formatAppVersion(pending.version)}
                </span>
              ) : (
                "Shown once connected"
              )}
            </dd>
          </div>
          <div>
            <dt>Quality</dt>
            <dd>{PRESETS[pending.preset]?.label || pending.preset}</dd>
          </div>
          <div>
            <dt>Status</dt>
            <dd>
              {contacting
                ? "Contacting device…"
                : waking
                  ? "Waiting for the host to wake…"
                  : pending.phase === "password"
                    ? "Device reached — enter the password"
                    : connecting
                      ? waitingApproval
                        ? "Waiting for the target to accept…"
                        : "Authenticating…"
                      : "Connection failed"}
            </dd>
          </div>
        </dl>

        {pending.phase === "error" && pending.error && (
          <div className="form-error pending-error" role="alert">
            {pending.error}
          </div>
        )}

        {contacting && (
          <div className="pending-status">
            <Loader2 size={17} className="spin" />
            <span>Contacting {pending.target}…</span>
          </div>
        )}

        {waking && (
          <div className="pending-status">
            <Loader2 size={17} className="spin" />
            <div>
              <strong>Wake packet sent</strong>
              <span>
                Waiting for {pending.hostname || pending.target} to wake and answer…
              </span>
            </div>
          </div>
        )}

        {waitingApproval && (
          <div className="pending-status pending-approval">
            <Loader2 size={17} className="spin" />
            <div>
              <strong>Waiting for {pending.hostname || "the target"} to accept…</strong>
              {approvalWaiting && (
                <span>
                  Compare code{" "}
                  <code>
                    {approvalWaiting.code.slice(0, 3)} {approvalWaiting.code.slice(3)}
                  </code>{" "}
                  with the target machine — or enter the password below to connect
                  immediately.
                </span>
              )}
            </div>
          </div>
        )}

        {pending.phase === "error" && !pending.address && (
          <div className="pending-wake">
            <div className="pending-wake-copy">
              <Power size={16} />
              <div>
                <strong>Wake this host on the local network</strong>
                <span>
                  Send a Wake-on-LAN magic packet, then wait up to a minute for the host
                  to wake. Requires Wake-on-LAN in the host’s BIOS and network adapter.
                </span>
              </div>
            </div>
            <div className="pending-wake-row">
              <div className="form-field">
                <label htmlFor="pending-wake-mac">Host MAC address</label>
                <input
                  id="pending-wake-mac"
                  value={pending.mac}
                  onChange={(event) => onChangeMac(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && isValidMac(pending.mac)) {
                      onWake(pending.mac);
                    }
                  }}
                  placeholder="AA:BB:CC:DD:EE:FF"
                  autoComplete="off"
                  spellCheck={false}
                />
              </div>
              <button
                type="button"
                className="button primary"
                disabled={!isValidMac(pending.mac)}
                onClick={() => onWake(pending.mac)}
              >
                <Power size={16} /> Wake &amp; retry
              </button>
            </div>
          </div>
        )}

        {canEnterPassword && (
          <>
            <div className="form-field pending-password-field">
              <label htmlFor="pending-password">Device password</label>
              <div className="input-shell">
                <LockKeyhole size={17} />
                <input
                  id="pending-password"
                  ref={passwordRef}
                  type={showPassword ? "text" : "password"}
                  value={pending.password}
                  onChange={(event) => onChangePassword(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter" && !connecting) submitConnect();
                  }}
                  placeholder="Enter the device password to connect directly"
                  autoComplete="off"
                  spellCheck={false}
                />
                <button
                  type="button"
                  className="input-action"
                  onClick={() => setShowPassword((value) => !value)}
                  aria-label={showPassword ? "Hide password" : "Show password"}
                >
                  {showPassword ? <EyeOff size={16} /> : <Eye size={16} />}
                </button>
              </div>
              <span className="mini-hint">
                With the host password the host accepts straight away — no approval
                prompt on the target.
              </span>
            </div>

            <div className="mini-toggle pending-remember">
              <div>
                <label>Remember password</label>
                <span>Save it after connecting, encrypted at rest on this machine</span>
              </div>
              <Switch
                checked={pending.remember}
                label="Remember password"
                onChange={onToggleRemember}
              />
            </div>
          </>
        )}

        <div className="pending-actions">
          {pending.phase === "error" && !pending.address && (
            <button
              type="button"
              className="button primary"
              onClick={onRetryContact}
            >
              Try again
            </button>
          )}

          {canEnterPassword && !waitingApproval && (
            <>
              <button
                type="button"
                className="button primary"
                disabled={!pending.password}
                onClick={() => onConnect(pending.password, "password")}
              >
                <KeyRound size={16} /> Connect with password
              </button>
              <button
                type="button"
                className="button secondary"
                onClick={() => onConnect("", "approval")}
              >
                Ask target to accept
              </button>
            </>
          )}

          {waitingApproval && (
            <button
              type="button"
              className="button primary"
              disabled={!pending.password}
              onClick={() => onSendProof(pending.password)}
            >
              <KeyRound size={16} /> Use password
            </button>
          )}

          {connecting && !waitingApproval && (
            <div className="pending-status">
              <Loader2 size={17} className="spin" />
              <span>Connecting…</span>
            </div>
          )}

          <button type="button" className="text-button" onClick={onClose}>
            Cancel <ArrowRight size={13} />
          </button>
        </div>
      </div>
    </div>
  );
}
