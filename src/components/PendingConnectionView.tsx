import { useEffect, useRef, useState } from "react";
import { ArrowRight, Eye, EyeOff, KeyRound, Loader2, LockKeyhole, Monitor, X } from "lucide-react";
import { Switch } from "./Switch";
import {
  PRESETS,
  formatAppVersion,
  formatId,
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
  phase: "contacting" | "password" | "connecting" | "error";
  error: string | null;
  /** The current password came from the saved-device vault. */
  saved: boolean;
}

export function PendingConnectionView({
  pending,
  approvalWaiting,
  onChangePassword,
  onToggleRemember,
  onConnect,
  onSendProof,
  onRetryContact,
  onClose,
}: {
  pending: PendingSession;
  approvalWaiting: ApprovalWaiting | null;
  onChangePassword: (password: string) => void;
  onToggleRemember: (remember: boolean) => void;
  onConnect: (password: string, mode: AuthMode) => void;
  onSendProof: (password: string) => void;
  onRetryContact: () => void;
  onClose: () => void;
}) {
  const [showPassword, setShowPassword] = useState(false);
  const passwordRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    if (pending.phase === "password") {
      window.setTimeout(() => passwordRef.current?.focus(), 50);
    }
  }, [pending.phase]);

  const contacting = pending.phase === "contacting";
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
              {pending.version
                ? formatAppVersion(pending.version)
                : "Shown once connected"}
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
                  placeholder="Enter the master password to connect directly"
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
                With the master password the host accepts straight away — no approval
                prompt on the target.
              </span>
            </div>

            <div className="mini-toggle pending-remember">
              <div>
                <label>Remember password</label>
                <span>Save it after connecting, encrypted with Windows DPAPI</span>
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
