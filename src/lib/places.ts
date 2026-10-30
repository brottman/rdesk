/** A remote folder the viewer pinned in the file transfer panel. */
export interface SavedPlace {
  path: string;
  label: string;
  at: number;
}

const KEY_PREFIX = "rdesk.filePlaces.v1";
const MAX_PLACES = 12;

function storageKey(hostId: string): string {
  return `${KEY_PREFIX}.${hostId || "unknown"}`;
}

export function readPlaces(hostId: string): SavedPlace[] {
  try {
    const raw = localStorage.getItem(storageKey(hostId));
    if (!raw) return [];
    const parsed = JSON.parse(raw) as SavedPlace[];
    if (!Array.isArray(parsed)) return [];
    return parsed
      .filter(
        (item) =>
          item &&
          typeof item.path === "string" &&
          item.path.length > 0 &&
          typeof item.label === "string" &&
          typeof item.at === "number",
      )
      .slice(0, MAX_PLACES);
  } catch {
    return [];
  }
}

function writePlaces(hostId: string, places: SavedPlace[]): SavedPlace[] {
  const next = places.slice(0, MAX_PLACES);
  try {
    localStorage.setItem(storageKey(hostId), JSON.stringify(next));
  } catch {
    // Storage is a convenience; a failed write must not break browsing.
  }
  return next;
}

/** Pins a remote folder, replacing any existing entry for the same path. */
export function addPlace(hostId: string, path: string, label?: string): SavedPlace[] {
  const trimmed = path.trim();
  if (!trimmed) return readPlaces(hostId);
  const existing = readPlaces(hostId).filter((item) => !samePath(item.path, trimmed));
  return writePlaces(hostId, [
    { path: trimmed, label: label || placeLabel(trimmed), at: Date.now() },
    ...existing,
  ]);
}

export function removePlace(hostId: string, path: string): SavedPlace[] {
  return writePlaces(
    hostId,
    readPlaces(hostId).filter((item) => !samePath(item.path, path)),
  );
}

/** Last path segment, so `C:\Users\Ada` shows as `Ada` and `C:\` as `C:`. */
export function placeLabel(path: string): string {
  const trimmed = path.trim().replace(/[\\/]+$/, "");
  if (!trimmed) return path.trim();
  const parts = trimmed.split(/[\\/]/);
  return parts[parts.length - 1] || trimmed;
}

/** Compares remote paths ignoring case and trailing separators. */
export function samePath(a: string, b: string): boolean {
  const norm = (value: string) =>
    value.trim().replace(/[\\/]+$/, "").toLowerCase();
  return norm(a) === norm(b);
}
