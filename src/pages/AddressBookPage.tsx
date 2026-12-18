import { useMemo, useState } from "react";
import {
  BookUser,
  KeyRound,
  Loader2,
  Monitor,
  Pencil,
  Play,
  Plus,
  Save,
  Search,
  Trash2,
  X,
} from "lucide-react";
import { ConfirmDialog } from "../components/ConfirmDialog";
import { relativeTime } from "../lib/recent";
import {
  formatId,
  type AddressBookEntry,
  type AddressEntryDraft,
  type SavedDevice,
} from "../lib/types";

/** Normalize a 9-digit ID, with or without a relay: prefix. */
function hostIdFromTarget(target: string): string {
  const clean = target.trim().replace(/^relay:/i, "").replace(/[\s-]/g, "");
  return /^[1-9]\d{8}$/.test(clean) ? clean : "";
}

function matches(entry: AddressBookEntry, query: string): boolean {
  const needle = query.trim().toLowerCase();
  if (!needle) return true;
  return [entry.label, entry.target, entry.hostId, entry.notes]
    .join(" ")
    .toLowerCase()
    .includes(needle);
}

export function AddressBookPage({
  entries,
  savedDevices,
  onConnect,
  onSave,
  onDelete,
  onSavePassword,
  onForgetPassword,
}: {
  entries: AddressBookEntry[];
  savedDevices: SavedDevice[];
  onConnect: (entry: AddressBookEntry) => void;
  onSave: (draft: AddressEntryDraft) => Promise<boolean>;
  onDelete: (id: string) => Promise<boolean>;
  onSavePassword: (
    hostId: string,
    label: string,
    target: string,
    password: string,
  ) => Promise<boolean>;
  onForgetPassword: (hostId: string) => Promise<boolean>;
}) {
  const [query, setQuery] = useState("");
  const [editing, setEditing] = useState<AddressBookEntry | "new" | null>(null);
  const [deleting, setDeleting] = useState<AddressBookEntry | null>(null);
  const [removing, setRemoving] = useState(false);

  const savedByHost = useMemo(
    () => new Set(savedDevices.map((device) => device.hostId)),
    [savedDevices],
  );
  const visible = useMemo(
    () => entries.filter((entry) => matches(entry, query)),
    [entries, query],
  );

  async function remove() {
    if (!deleting || removing) return;
    setRemoving(true);
    const ok = await onDelete(deleting.id);
    setRemoving(false);
    if (ok) setDeleting(null);
  }

  return (
    <div className="page address-page">
      <header className="page-header">
        <div>
          <div className="eyebrow-row">
            <span className="eyebrow">Contacts</span>
            <span className="mini-pill">
              <BookUser size={13} /> {entries.length} saved
            </span>
          </div>
          <h1>Address Book</h1>
          <p className="page-sub">
            Devices you can reach by 9-digit ID, LAN address, or through your relay.
            Successful connections are added automatically.
          </p>
        </div>
        <button className="button primary" onClick={() => setEditing("new")}>
          <Plus size={16} /> Add device
        </button>
      </header>

      <section className="card address-card">
        <div className="address-toolbar">
          <div className="input-shell address-search">
            <Search size={15} />
            <input
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder="Search name, ID, address, or notes"
              aria-label="Search the address book"
            />
            {query && (
              <button
                className="input-action"
                onClick={() => setQuery("")}
                aria-label="Clear search"
              >
                <X size={14} />
              </button>
            )}
          </div>
          <span className="address-count">
            {query ? `${visible.length} of ${entries.length}` : `${entries.length} device${entries.length === 1 ? "" : "s"}`}
          </span>
        </div>

        {entries.length === 0 ? (
          <div className="empty-state">
            <BookUser size={24} />
            <strong>No saved devices yet</strong>
            <span>
              Add one here, or connect to a device — successful connections are remembered.
            </span>
          </div>
        ) : visible.length === 0 ? (
          <div className="empty-state">
            <Search size={24} />
            <strong>No matches</strong>
            <span>Try a different name, ID, or address.</span>
          </div>
        ) : (
          <div className="address-list">
            {visible.map((entry) => {
              const saved = savedByHost.has(entry.hostId);
              const hasId = /^\d{9}$/.test(entry.hostId);
              const targetId = hostIdFromTarget(entry.target);
              const targetIsId = !!targetId && targetId === entry.hostId;
              const viaRelay = /^relay:/i.test(entry.target.trim());
              // The host reports its ID even when we dial an IP address, so show
              // the ID as the primary identity and keep the dialed address as
              // secondary context.
              const location = hasId
                ? `${viaRelay ? "relay · " : ""}${formatId(entry.hostId)}${
                    targetIsId ? "" : ` · ${entry.target}`
                  }`
                : entry.target;
              return (
                <div className="address-row" key={entry.id}>
                  <span className="peer-avatar online">
                    <Monitor size={18} />
                  </span>
                  <div className="address-info">
                    <div className="address-title">
                      <strong>{entry.label}</strong>
                      {saved && (
                        <span
                          className="saved-key"
                          title="Saved password for this host"
                          aria-label="Saved password for this host"
                        >
                          <KeyRound size={12} />
                        </span>
                      )}
                    </div>
                    <span className="address-sub">
                      {location}
                      {entry.lastConnected
                        ? ` · connected ${relativeTime(entry.lastConnected)}`
                        : ""}
                    </span>
                    {entry.notes && <p className="address-notes">{entry.notes}</p>}
                  </div>
                  <div className="address-actions">
                    <button
                      className="button primary small"
                      onClick={() => onConnect(entry)}
                    >
                      <Play size={13} /> Connect
                    </button>
                    <button
                      className="icon-button ghost"
                      title="Edit"
                      aria-label={`Edit ${entry.label}`}
                      onClick={() => setEditing(entry)}
                    >
                      <Pencil size={15} />
                    </button>
                    <button
                      className="icon-button ghost danger"
                      title="Remove"
                      aria-label={`Remove ${entry.label}`}
                      onClick={() => setDeleting(entry)}
                    >
                      <Trash2 size={15} />
                    </button>
                  </div>
                </div>
              );
            })}
          </div>
        )}
      </section>

      {editing && (
        <EntryDialog
          key={editing === "new" ? "new" : editing.id}
          entry={editing === "new" ? null : editing}
          savedDevices={savedDevices}
          onClose={() => setEditing(null)}
          onSave={onSave}
          onSavePassword={onSavePassword}
          onForgetPassword={onForgetPassword}
        />
      )}

      <ConfirmDialog
        open={!!deleting}
        title="Remove from the address book?"
        description={
          <>
            <strong>{deleting?.label}</strong> will be removed from this list. A saved
            password, if any, stays in Settings until you forget it there.
          </>
        }
        confirmLabel={removing ? "Removing…" : "Remove"}
        danger
        onCancel={() => setDeleting(null)}
        onConfirm={() => void remove()}
      />
    </div>
  );
}

function EntryDialog({
  entry,
  savedDevices,
  onClose,
  onSave,
  onSavePassword,
  onForgetPassword,
}: {
  entry: AddressBookEntry | null;
  savedDevices: SavedDevice[];
  onClose: () => void;
  onSave: (draft: AddressEntryDraft) => Promise<boolean>;
  onSavePassword: (
    hostId: string,
    label: string,
    target: string,
    password: string,
  ) => Promise<boolean>;
  onForgetPassword: (hostId: string) => Promise<boolean>;
}) {
  const [label, setLabel] = useState(entry?.label ?? "");
  const [target, setTarget] = useState(entry?.target ?? "");
  const [notes, setNotes] = useState(entry?.notes ?? "");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const hostId = hostIdFromTarget(target);
  const savedHostId = entry?.hostId ?? hostId;
  const isSaved = savedDevices.some((device) => device.hostId === savedHostId);

  async function submit(event: React.FormEvent) {
    event.preventDefault();
    if (busy) return;
    if (!target.trim()) {
      setError("Enter a 9-digit ID or an IP:port address.");
      return;
    }
    setBusy(true);
    setError(null);
    try {
      const ok = await onSave({
        id: entry?.id ?? "",
        label: label.trim(),
        target: target.trim(),
        hostId,
        notes: notes.trim(),
      });
      if (!ok) return;
      if (password) {
        await onSavePassword(
          hostId,
          label.trim() || formatId(hostId),
          target.trim(),
          password,
        );
      }
      onClose();
    } finally {
      setBusy(false);
    }
  }

  async function forget() {
    if (!entry?.hostId) return;
    const ok = await onForgetPassword(entry.hostId);
    if (ok) onClose();
  }

  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <form
        className="modal address-modal"
        onMouseDown={(event) => event.stopPropagation()}
        onSubmit={(event) => void submit(event)}
      >
        <div className="modal-head">
          <div className="modal-icon accent">
            <BookUser size={20} />
          </div>
          <div>
            <h2>{entry ? "Edit device" : "Add a device"}</h2>
            <div className="modal-copy">
              A 9-digit ID works on the LAN and through the relay. You can also store a
              direct IP:port address.
            </div>
          </div>
          <button
            type="button"
            className="icon-button ghost"
            onClick={onClose}
            aria-label="Close"
          >
            <X size={17} />
          </button>
        </div>

        <div className="address-form">
          <div className="form-field">
            <label htmlFor="address-label">Name</label>
            <div className="input-shell">
              <BookUser size={15} />
              <input
                id="address-label"
                value={label}
                onChange={(event) => setLabel(event.target.value)}
                placeholder="Office PC"
                maxLength={64}
                autoFocus
              />
            </div>
          </div>

          <div className="form-field">
            <label htmlFor="address-target">Device ID or address</label>
            <div className="input-shell">
              <Monitor size={15} />
              <input
                id="address-target"
                value={target}
                onChange={(event) => setTarget(event.target.value)}
                placeholder="123 456 789 or 192.168.1.20:47100"
                maxLength={255}
              />
            </div>
          </div>

          <div className="form-field">
            <label htmlFor="address-notes">Notes (optional)</label>
            <textarea
              id="address-notes"
              className="address-textarea"
              value={notes}
              onChange={(event) => setNotes(event.target.value)}
              placeholder="Where it is, what it is used for…"
              maxLength={500}
              rows={3}
            />
          </div>

          {hostId && (
            <div className="form-field">
              <label htmlFor="address-password">
                {isSaved ? "Replace saved password (optional)" : "Saved password (optional)"}
              </label>
              <div className="input-shell">
                <KeyRound size={15} />
                <input
                  id="address-password"
                  type="password"
                  value={password}
                  onChange={(event) => setPassword(event.target.value)}
                  placeholder={isSaved ? "Leave empty to keep the current one" : "Leave empty to ask each time"}
                  maxLength={64}
                />
              </div>
            </div>
          )}

          {isSaved && entry?.hostId && (
            <button
              type="button"
              className="text-button danger-text"
              onClick={() => void forget()}
            >
              <Trash2 size={14} /> Forget the saved password
            </button>
          )}
        </div>

        {error && <div className="form-error standalone">{error}</div>}

        <div className="modal-actions">
          <button type="button" className="button secondary" onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="button primary" disabled={busy}>
            {busy ? <Loader2 size={16} className="spin" /> : <Save size={16} />}
            {busy ? "Saving…" : "Save device"}
          </button>
        </div>
      </form>
    </div>
  );
}
