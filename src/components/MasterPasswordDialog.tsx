import { useEffect, useState } from "react";
import { KeyRound, Loader2, X } from "lucide-react";
import { errorText } from "../lib/api";

const MIN_LENGTH = 12;

/**
 * Hidden system master password editor. The master password is stored
 * separately from the user-facing host password shown on Home; either one can
 * authenticate a connection without an approval prompt on the host.
 */
export function MasterPasswordDialog({
  open,
  mode = "setup",
  onSubmit,
  onSkip,
}: {
  open: boolean;
  /** "setup" is the first-run offer; "change" is the hidden-shortcut editor. */
  mode?: "setup" | "change";
  /** Throws on failure; the dialog stays open and shows the error. */
  onSubmit: (password: string) => Promise<void>;
  onSkip: () => Promise<void>;
}) {
  const [password, setPassword] = useState("");
  const [confirmation, setConfirmation] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setPassword("");
    setConfirmation("");
    setError(null);
    setBusy(false);
  }, [open]);

  if (!open) return null;

  const mismatch = confirmation.length > 0 && password !== confirmation;
  const tooShort = password.length > 0 && password.length < MIN_LENGTH;
  const canSubmit =
    !busy && password.length >= MIN_LENGTH && password === confirmation;

  async function submit() {
    if (!canSubmit) return;
    setBusy(true);
    setError(null);
    try {
      await onSubmit(password);
    } catch (failure) {
      setError(errorText(failure));
      setBusy(false);
    }
  }

  async function skip() {
    setBusy(true);
    setError(null);
    try {
      await onSkip();
    } catch (failure) {
      setError(errorText(failure));
      setBusy(false);
    }
  }

  return (
    <div className="modal-backdrop">
      <div
        className="modal"
        role="dialog"
        aria-modal="true"
        aria-labelledby="master-password-title"
      >
        <div className="modal-head">
          <div className="modal-icon accent">
            <KeyRound size={20} />
          </div>
          <div>
            <h2 id="master-password-title">
              {mode === "change" ? "Change master password" : "Set your master password"}
            </h2>
            <div className="modal-copy">
              {mode === "change"
                ? "Enter a new hidden system master password for this computer. It is kept separate from the host password shown on Home and works as an alternate password for connections. Anyone who knows it can connect without an approval prompt. Active viewers stay connected."
                : "Choose a hidden system master password for this computer. It is kept separate from the host password shown on Home and works as an alternate password for direct and relay connections. Anyone who knows it can connect without an approval prompt, so make it long. It does not replace the host password."}
            </div>
          </div>
          <button
            type="button"
            className="icon-button ghost"
            onClick={() => void skip()}
            disabled={busy}
            aria-label="Skip for now"
          >
            <X size={17} />
          </button>
        </div>

        <div className="modal-body">
          <label className="field-label" htmlFor="master-password">
            Master password
          </label>
          <input
            id="master-password"
            type="password"
            value={password}
            autoFocus
            autoComplete="new-password"
            style={{ width: "100%", marginTop: 6 }}
            onChange={(event) => {
              setPassword(event.target.value);
              setError(null);
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter") void submit();
            }}
          />
          <label
            className="field-label"
            htmlFor="master-password-confirm"
            style={{ display: "block", marginTop: 12 }}
          >
            Confirm master password
          </label>
          <input
            id="master-password-confirm"
            type="password"
            value={confirmation}
            autoComplete="new-password"
            style={{ width: "100%", marginTop: 6 }}
            onChange={(event) => {
              setConfirmation(event.target.value);
              setError(null);
            }}
            onKeyDown={(event) => {
              if (event.key === "Enter") void submit();
            }}
          />
          {tooShort && (
            <p style={{ color: "var(--red)", marginTop: 8 }}>
              Use at least {MIN_LENGTH} characters.
            </p>
          )}
          {mismatch && (
            <p style={{ color: "var(--red)", marginTop: 8 }}>
              Passwords do not match.
            </p>
          )}
          {error && (
            <p style={{ color: "var(--red)", marginTop: 8 }} role="alert">
              {error}
            </p>
          )}
        </div>

        <div className="modal-actions">
          <button
            type="button"
            className="button secondary"
            onClick={() => void skip()}
            disabled={busy}
            style={{ marginRight: "auto" }}
          >
            {mode === "change" ? "Cancel" : "Skip for now"}
          </button>
          <button
            type="button"
            className="button primary"
            disabled={!canSubmit}
            onClick={() => void submit()}
          >
            {busy ? <Loader2 size={15} className="spin" /> : null}
            {mode === "change" ? "Change password" : "Set master password"}
          </button>
        </div>
      </div>
    </div>
  );
}
