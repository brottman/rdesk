import { Monitor, Plus, X } from "lucide-react";
import { formatAppVersion } from "../lib/types";

export interface SessionTabItem {
  viewerId: number;
  hostname: string;
  peerAddr: string;
  version?: string;
}

export function SessionTabs({
  sessions,
  activeViewerId,
  onSelect,
  onClose,
  onNew,
}: {
  sessions: SessionTabItem[];
  activeViewerId: number | null;
  onSelect: (viewerId: number) => void;
  onClose: (viewerId: number) => void;
  onNew: () => void;
}) {
  return (
    <div className="session-tabs" role="tablist" aria-label="Remote sessions">
      {sessions.map((session) => {
        const active = session.viewerId === activeViewerId;
        return (
          <div
            key={session.viewerId}
            role="tab"
            aria-selected={active}
            tabIndex={0}
            className={`session-tab ${active ? "active" : ""}`}
            title={`${session.hostname || "Remote device"}${session.version ? ` · ${formatAppVersion(session.version)}` : ""} · ${session.peerAddr}`}
            onClick={() => onSelect(session.viewerId)}
            onKeyDown={(event) => {
              if (event.target !== event.currentTarget) return;
              if (event.key === "Enter" || event.key === " ") {
                event.preventDefault();
                onSelect(session.viewerId);
              }
            }}
          >
            <Monitor size={14} />
            <span className="session-tab-label">
              {session.hostname || "Remote device"}
            </span>
            {session.version && (
              <span className="session-tab-version">
                {formatAppVersion(session.version)}
              </span>
            )}
            <button
              type="button"
              className="session-tab-close"
              aria-label={`Close ${session.hostname || "session"}`}
              title="Close session"
              onClick={(event) => {
                event.stopPropagation();
                onClose(session.viewerId);
              }}
            >
              <X size={13} />
            </button>
          </div>
        );
      })}
      <button
        type="button"
        className="session-tab-new"
        title="New session"
        aria-label="New session"
        onClick={onNew}
      >
        <Plus size={16} />
      </button>
    </div>
  );
}
