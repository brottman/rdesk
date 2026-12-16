/**
 * Per-host display remembered by the viewer. The host advertises displays at
 * session start; the viewer re-selects the remembered one (including the
 * all-displays composite) without any host-side setting. Purely local
 * convenience storage, like saved file places.
 */
const KEY_PREFIX = "rdesk.displayPref.v1";

function storageKey(hostId: string): string {
  return `${KEY_PREFIX}.${hostId}`;
}

/** Display index last chosen for this host, or null when none was chosen. */
export function readRememberedDisplay(hostId: string): number | null {
  if (!hostId) return null;
  try {
    const raw = localStorage.getItem(storageKey(hostId));
    if (raw === null) return null;
    const index = Number(raw);
    return Number.isInteger(index) && index >= 0 ? index : null;
  } catch {
    return null;
  }
}

/** Records the display the viewer picked for this host. */
export function rememberDisplay(hostId: string, index: number): void {
  if (!hostId || !Number.isInteger(index) || index < 0) return;
  try {
    localStorage.setItem(storageKey(hostId), String(index));
  } catch {
    // Storage is a convenience; a failed write must not break the session.
  }
}
