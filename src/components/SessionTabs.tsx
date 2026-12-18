import { useState } from "react";
import {
  Copy,
  FolderOpen,
  Monitor,
  Plus,
  RefreshCw,
  RotateCcw,
  Terminal,
  Trash2,
  X,
} from "lucide-react";
import { ContextMenu } from "./ContextMenu";

export interface SessionTabItem {
  viewerId: number;
  hostname: string;
  peerAddr: string;
  hostId: string;
}

export function SessionTabs({
  sessions,
  activeViewerId,
  onSelect,
  onClose,
  onRestart,
  onTerminal,
  onFiles,
  onCopyId,
  onForgetPassword,
  onUpdateHost,
  onWindowsUpdate,
  savedHostIds,
  onNew,
}: {
  sessions: SessionTabItem[];
  activeViewerId: number | null;
  onSelect: (viewerId: number) => void;
  onClose: (viewerId: number) => void;
  onRestart: (viewerId: number) => void;
  onTerminal: (viewerId: number) => void;
  onFiles: (viewerId: number) => void;
  onCopyId: (viewerId: number) => void;
  onForgetPassword: (viewerId: number) => void;
  onUpdateHost: (viewerId: number) => void;
  onWindowsUpdate: (viewerId: number) => void;
  savedHostIds: string[];
  onNew: () => void;
}) {
  const [menu, setMenu] = useState<{ x: number; y: number; viewerId: number } | null>(
    null,
  );
  const menuSession = menu
    ? sessions.find((session) => session.viewerId === menu.viewerId)
    : null;
  const menuHostId = menuSession?.hostId || "";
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
            title={`${session.hostname || "Remote device"} · ${session.peerAddr} · Middle-click to close`}
            onClick={() => onSelect(session.viewerId)}
            onMouseDown={(event) => {
              if (event.button === 1) {
                event.preventDefault();
                event.stopPropagation();
                onClose(session.viewerId);
              }
            }}
            onAuxClick={(event) => {
              if (event.button === 1) event.preventDefault();
            }}
            onContextMenu={(event) => {
              event.preventDefault();
              event.stopPropagation();
              setMenu({
                x: event.clientX,
                y: event.clientY,
                viewerId: session.viewerId,
              });
            }}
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
      {menu && (
        <ContextMenu
          position={{ x: menu.x, y: menu.y }}
          onClose={() => setMenu(null)}
          items={[
            {
              label: "Open CLI",
              icon: <Terminal size={14} />,
              onSelect: () => onTerminal(menu.viewerId),
            },
            {
              label: "Open files",
              icon: <FolderOpen size={14} />,
              onSelect: () => onFiles(menu.viewerId),
            },
            {
              label: "Copy device ID",
              icon: <Copy size={14} />,
              disabled: !menuHostId,
              onSelect: () => onCopyId(menu.viewerId),
            },
            {
              label: "Update host now",
              icon: <RefreshCw size={14} />,
              disabled: !menuHostId && !menuSession?.peerAddr,
              onSelect: () => onUpdateHost(menu.viewerId),
            },
            {
              label: "Install Windows updates",
              icon: <RefreshCw size={14} />,
              danger: true,
              disabled:
                !menuSession || (!menuSession.hostId && !menuSession.peerAddr),
              onSelect: () => onWindowsUpdate(menu.viewerId),
            },
            {
              label: "Forget saved password",
              icon: <Trash2 size={14} />,
              danger: true,
              disabled: !menuHostId || !savedHostIds.includes(menuHostId),
              onSelect: () => onForgetPassword(menu.viewerId),
            },
            {
              label: "Restart machine",
              icon: <RotateCcw size={14} />,
              danger: true,
              onSelect: () => onRestart(menu.viewerId),
            },
          ]}
        />
      )}
    </div>
  );
}
