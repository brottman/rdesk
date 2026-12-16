const KEY = "rdesk.wol.macs.v1";

/** Stable key for a remembered Wake-on-LAN MAC: host ID when known, else target. */
export function wolKey(hostId: string, target: string): string {
  const id = hostId.trim();
  if (id) return `id:${id}`;
  const cleanTarget = target.trim().replace(/^relay:/i, "");
  if (/^[1-9]\d{8}$/.test(cleanTarget)) return `id:${cleanTarget}`;
  return `target:${target.trim().toLowerCase()}`;
}

/** Normalize `aa-bb-...`, `aabb.ccdd.eeff`, etc. into `AA:BB:CC:DD:EE:FF`. */
export function normalizeMac(input: string): string | null {
  const cleaned = input.trim().replace(/[:\-.\s]/g, "").toUpperCase();
  if (!/^[0-9A-F]{12}$/.test(cleaned)) return null;
  const pairs = cleaned.match(/.{2}/g);
  return pairs ? pairs.join(":") : null;
}

export function isValidMac(input: string): boolean {
  return normalizeMac(input) !== null;
}

function readMap(): Record<string, string> {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return {};
    const parsed = JSON.parse(raw) as unknown;
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    const map: Record<string, string> = {};
    for (const [key, value] of Object.entries(parsed)) {
      if (typeof value === "string" && isValidMac(value)) {
        map[key] = normalizeMac(value) || "";
      }
    }
    return map;
  } catch {
    return {};
  }
}

export function readMac(key: string): string {
  return readMap()[key] || "";
}

export function rememberMac(key: string, mac: string): void {
  const normalized = normalizeMac(mac);
  if (!normalized) return;
  const map = readMap();
  map[key] = normalized;
  try {
    localStorage.setItem(KEY, JSON.stringify(map));
  } catch {
    // Storage is optional; waking still works without remembering the MAC.
  }
}
