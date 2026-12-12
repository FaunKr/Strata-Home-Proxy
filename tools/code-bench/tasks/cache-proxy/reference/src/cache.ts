// The proxy's cache: one entry per variant of a path and query.

export interface Response {
  status: number;
  headers: Headers;
  body: ByteBody;
}

export type Headers = Record<string, string>;

export interface Stored {
  varyNames: string[];
  varyValues: string[];
  etag: string | null;
  lifetime: number;
  storedAt: number;
  status: number;
  headers: Headers;
  body: ByteBody;
}

export const HOP_BY_HOP = [
  "connection",
  "keep-alive",
  "transfer-encoding",
  "upgrade",
  "proxy-connection",
];

// At most this many stored answers; the oldest one goes first.
const LIMIT = 1024;

export function normalizeHeaders(raw: Record<string, string | string[] | undefined>): Headers {
  const headers: Headers = {};
  for (const [name, value] of Object.entries(raw)) {
    if (value === undefined) continue;
    headers[name.toLowerCase()] = Array.isArray(value) ? value.join(", ") : value;
  }
  return headers;
}

/** `Cache-Control`'s directives, names lowercased, values without quotes. */
export function directives(value: string | undefined): Map<string, string> {
  const found = new Map<string, string>();
  for (const part of (value ?? "").split(",")) {
    const [name, ...rest] = part.trim().split("=");
    if (!name) continue;
    found.set(name.toLowerCase(), rest.join("=").replace(/^"|"$/g, ""));
  }
  return found;
}

/** The stored lifetime in seconds, or null when the answer may not be stored. */
export function lifetime(headers: Headers): number | null {
  const cacheControl = directives(headers["cache-control"]);
  if (cacheControl.has("no-store") || cacheControl.has("private")) return null;
  const text = cacheControl.has("s-maxage")
    ? cacheControl.get("s-maxage")
    : cacheControl.get("max-age");
  if (text === undefined || text === null || text === "") return null;
  const seconds = Number(text);
  if (!Number.isInteger(seconds) || seconds < 0) return null;
  return seconds;
}

export function varyNames(headers: Headers): string[] | null {
  const value = headers["vary"];
  if (value === undefined) return [];
  const names = value
    .split(",")
    .map((name) => name.trim().toLowerCase())
    .filter((name) => name.length > 0);
  if (names.includes("*")) return null;
  return names.sort();
}

function headerValue(headers: Headers, name: string): string {
  return headers[name] ?? "";
}

export function age(entry: Stored, now: number): number {
  return Math.floor((now - entry.storedAt) / 1000);
}

export function fresh(entry: Stored, now: number): boolean {
  return age(entry, now) < entry.lifetime;
}

export class Cache {
  private entries = new Map<string, Stored[]>();

  /** The stored answer for this request's variant, when there is one. */
  find(path: string, requestHeaders: Headers): Stored | undefined {
    for (const entry of this.entries.get(path) ?? []) {
      if (
        entry.varyNames.every(
          (name, index) => headerValue(requestHeaders, name) === entry.varyValues[index],
        )
      ) {
        return entry;
      }
    }
    return undefined;
  }

  /** Stores `response` when it may be stored; the entry it replaced. */
  store(path: string, requestHeaders: Headers, response: Response, now: number): Stored | null {
    if (response.status !== 200) return null;
    const seconds = lifetime(response.headers);
    const names = varyNames(response.headers);
    if (seconds === null || names === null) return null;
    const values = names.map((name) => headerValue(requestHeaders, name));
    const entry: Stored = {
      varyNames: names,
      varyValues: values,
      etag: response.headers["etag"] ?? null,
      lifetime: seconds,
      storedAt: now,
      status: response.status,
      headers: { ...response.headers },
      body: response.body,
    };
    const kept = (this.entries.get(path) ?? []).filter(
      (other) =>
        !(
          other.varyNames.length === names.length &&
          other.varyNames.every((name, index) => name === names[index]) &&
          other.varyValues.every((value, index) => value === values[index])
        ),
    );
    kept.push(entry);
    while (kept.length > LIMIT) kept.shift();
    this.entries.set(path, kept);
    return entry;
  }

  /** A `304` refreshes the stored answer's headers and restarts its age. */
  refresh(entry: Stored, response: Response, now: number): boolean {
    for (const [name, value] of Object.entries(response.headers)) {
      if (!HOP_BY_HOP.includes(name)) entry.headers[name] = value;
    }
    entry.headers["content-length"] = String(entry.body.length);
    const seconds = lifetime(entry.headers);
    if (seconds === null) return false;
    entry.lifetime = seconds;
    entry.etag = entry.headers["etag"] ?? null;
    entry.storedAt = now;
    return true;
  }

  invalidate(path: string): void {
    this.entries.delete(path);
  }

  remove(path: string, entry: Stored): void {
    this.entries.set(
      path,
      (this.entries.get(path) ?? []).filter((other) => other !== entry),
    );
  }
}
