export interface RecentSession {
  target: string;
  label: string;
  at: number;
  hostId?: string;
}

const KEY = "rottmandesk.recent.v1";
/// Pre-rename storage key, read once so recent sessions survive the rebrand.
const LEGACY_KEY = "tauridesk.recent.v1";

export function readRecent(): RecentSession[] {
  try {
    const current = localStorage.getItem(KEY);
    const raw = current ?? localStorage.getItem(LEGACY_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as RecentSession[];
    if (!Array.isArray(parsed)) return [];
    const items = parsed
      .filter(
        (item) =>
          item &&
          typeof item.target === "string" &&
          typeof item.label === "string" &&
          typeof item.at === "number",
      )
      .slice(0, 6);
    if (!current) {
      try {
        localStorage.setItem(KEY, JSON.stringify(items));
      } catch {
        // Migration is optional; storage can be unavailable.
      }
    }
    return items;
  } catch {
    return [];
  }
}

export function addRecent(target: string, label: string, hostId?: string): void {
  const existing = readRecent().filter(
    (item) => item.target !== target && (!hostId || item.hostId !== hostId),
  );
  const next = [{ target, label, at: Date.now(), hostId }, ...existing].slice(0, 6);
  try {
    localStorage.setItem(KEY, JSON.stringify(next));
  } catch {
    // Storage is a convenience; a failed write must not break connecting.
  }
}

export function relativeTime(timestamp: number): string {
  const seconds = Math.max(0, Math.round((Date.now() - timestamp) / 1000));
  if (seconds < 60) return "just now";
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes} min ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} hr ago`;
  const days = Math.floor(hours / 24);
  return days === 1 ? "yesterday" : `${days} days ago`;
}
