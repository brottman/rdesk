import {
  BookUser,
  CircleHelp,
  Folder,
  Monitor,
  RefreshCw,
  Settings,
  Wifi,
} from "lucide-react";
import { Logo } from "./Logo";
import { formatAppVersion } from "../lib/types";

export type NavPage = "home" | "address" | "settings";
export type NavItem = "remote" | "files" | "address" | "settings";

/** `short` labels the phone tab bar, where four tabs share ~400 px. */
const ITEMS: {
  id: NavItem;
  label: string;
  short: string;
  icon: typeof Monitor;
  page?: NavPage;
}[] = [
  { id: "remote", label: "Remote Control", short: "Remote", icon: Monitor, page: "home" },
  { id: "files", label: "File Transfer", short: "Files", icon: Folder },
  { id: "address", label: "Address Book", short: "Contacts", icon: BookUser, page: "address" },
  { id: "settings", label: "Settings", short: "Settings", icon: Settings, page: "settings" },
];

export function Sidebar({
  page,
  running,
  connected,
  peer,
  relay,
  relayConfigured,
  version,
  updateStatus,
  onUpdate,
  onNavigate,
  onFiles,
  onSoon,
}: {
  page: NavPage | null;
  running: boolean;
  connected: boolean;
  peer: string | null;
  relay: boolean;
  relayConfigured: boolean;
  version: string;
  updateStatus: "idle" | "checking" | "installing";
  onUpdate: () => void;
  onNavigate: (page: NavPage) => void;
  onFiles: () => void;
  onSoon: (feature: string) => void;
}) {
  return (
    <aside className="sidebar">
      <div className="brand">
        <Logo size={36} />
        <div className="brand-text">
          <span className="brand-name">rDesk</span>
          <span className="brand-sub">Remote Desktop</span>
        </div>
      </div>

      <nav className="nav" aria-label="Main navigation">
        <div className="nav-label">Workspace</div>
        {ITEMS.map((item) => {
          const Icon = item.icon;
          const active =
            (item.id === "remote" && page === "home") ||
            (item.id === "address" && page === "address") ||
            (item.id === "settings" && page === "settings");
          return (
            <button
              key={item.id}
              className={`nav-item ${active ? "active" : ""}`}
              onClick={() => {
                if (item.id === "files") {
                  onFiles();
                  return;
                }
                if (item.page) onNavigate(item.page);
                else onSoon(item.label);
              }}
              aria-current={active ? "page" : undefined}
            >
              <Icon size={19} strokeWidth={active ? 2.2 : 1.8} />
              {/* Both labels are in the DOM; CSS shows one per breakpoint, so
                  there is no layout shift or resize listener. */}
              <span className="nav-text-long">{item.label}</span>
              <span className="nav-text-short">{item.short}</span>
              {!item.page && item.id !== "files" && <span className="soon">Soon</span>}
            </button>
          );
        })}
      </nav>

      <div className="sidebar-spacer" />

      <button
        type="button"
        className="help-link sidebar-update"
        onClick={onUpdate}
        disabled={updateStatus !== "idle"}
        title="Check GitHub and install the newest rDesk release in one click"
      >
        <RefreshCw
          size={17}
          className={updateStatus !== "idle" ? "spin" : undefined}
        />
        <span>
          {updateStatus === "checking"
            ? "Checking for updates…"
            : updateStatus === "installing"
              ? "Installing update…"
              : "Check & install update"}
        </span>
      </button>

      <button className="help-link" onClick={() => onSoon("Help")}>
        <CircleHelp size={17} />
        <span>Help &amp; connection guide</span>
      </button>

      <div className={`host-card ${connected ? "in-session" : ""}`}>
        <div className="host-card-head">
          <span className={`status-dot ${connected ? "session" : running ? "online" : "offline"}`} />
          <span>
            {connected ? "Session active" : running ? "Host online" : "Host offline"}
          </span>
          <Wifi size={15} className="host-wifi" />
        </div>
        <p>
          {connected
            ? `${peer || "A viewer"} is connected to this device.`
            : running
              ? `Listening for encrypted ${relayConfigured ? "LAN and relay" : "LAN"} sessions.`
              : "Start remote control to accept connections."}
        </p>
        <div className="host-card-foot">
          <span>
            {relayConfigured
              ? relay
                ? "LAN + relay"
                : "LAN · relay offline"
              : "LAN only"}
          </span>
          <span>{formatAppVersion(version)}</span>
        </div>
      </div>
    </aside>
  );
}
