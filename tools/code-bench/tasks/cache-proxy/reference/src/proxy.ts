// Forwarding to the origin and answering from the cache.

import {
  Cache,
  HOP_BY_HOP,
  Headers,
  Response,
  Stored,
  age,
  directives,
  fresh,
  normalizeHeaders,
} from "./cache";

const http: any = require("http");

export interface Origin {
  hostname: string;
  port: number;
}

export type InFlight = Map<string, Promise<Response>>;

function withoutHopByHop(headers: Headers): Headers {
  const kept: Headers = {};
  for (const [name, value] of Object.entries(headers)) {
    if (!HOP_BY_HOP.includes(name)) kept[name] = value;
  }
  return kept;
}

export function fetchOrigin(
  origin: Origin,
  method: string,
  path: string,
  headers: Headers,
  body: ByteBody,
): Promise<Response> {
  return new Promise((resolve, reject) => {
    const sent = withoutHopByHop(headers);
    delete sent["content-length"];
    sent["host"] = origin.port === 80 ? origin.hostname : `${origin.hostname}:${origin.port}`;
    const request: ClientRequest = http.request(
      {
        hostname: origin.hostname,
        port: origin.port,
        path,
        method,
        headers: sent,
      },
      (response: IncomingMessage) => {
        const chunks: ByteBody[] = [];
        response.on("data", (chunk: ByteBody) => chunks.push(chunk));
        response.on("end", () =>
          resolve({
            status: response.statusCode ?? 502,
            headers: normalizeHeaders(response.headers),
            body: Buffer.concat(chunks),
          }),
        );
        response.on("error", reject);
      },
    );
    request.on("error", reject);
    request.setTimeout(15000, () => {
      request.destroy(new Error("the origin did not answer in time"));
    });
    request.end(body);
  });
}

function readBody(request: IncomingMessage): Promise<ByteBody> {
  return new Promise((resolve, reject) => {
    const chunks: ByteBody[] = [];
    request.on("data", (chunk: ByteBody) => chunks.push(chunk));
    request.on("end", () => resolve(Buffer.concat(chunks)));
    request.on("error", reject);
  });
}

export function clientTagMatches(header: string | undefined, etag: string | null): boolean {
  if (!header || !etag) return false;
  return header
    .split(",")
    .map((tag) => tag.trim())
    .some((tag) => tag === "*" || tag === etag);
}

function answer(
  response: ServerResponse,
  status: number,
  headers: Headers,
  body: ByteBody | undefined,
  cacheState: string,
  entryAge?: number,
): void {
  const sent = withoutHopByHop(headers);
  delete sent["content-length"];
  if (status === 304) delete sent["content-length"];
  sent["x-cache"] = cacheState;
  if (entryAge !== undefined) sent["age"] = String(entryAge);
  if (body !== undefined) sent["content-length"] = String(body.length);
  response.writeHead(status, sent);
  response.end(body);
}

function answerFromEntry(
  response: ServerResponse,
  entry: Stored,
  status: number,
  cacheState: string,
  now: number,
): void {
  answer(
    response,
    status,
    entry.headers,
    status === 304 ? undefined : entry.body,
    cacheState,
    age(entry, now),
  );
}

function answerFromResponse(
  response: ServerResponse,
  originResponse: Response,
  cacheState: string,
): void {
  answer(
    response,
    originResponse.status,
    originResponse.headers,
    originResponse.status === 304 ? undefined : originResponse.body,
    cacheState,
  );
}

function flightKey(path: string, requestHeaders: Headers): string {
  const ignored = new Set(["if-none-match", "cache-control", "pragma", "connection", "host"]);
  const pairs = Object.entries(requestHeaders)
    .filter(([name]) => !ignored.has(name))
    .sort(([left], [right]) => (left < right ? -1 : 1));
  return JSON.stringify([path, pairs]);
}

function isInvalidating(method: string, status: number): boolean {
  if (!["POST", "PUT", "PATCH", "DELETE"].includes(method)) return false;
  return status >= 200 && status < 400;
}

async function revalidate(
  response: ServerResponse,
  origin: Origin,
  cache: Cache,
  path: string,
  requestHeaders: Headers,
  entry: Stored,
  body: ByteBody,
  now: number,
): Promise<void> {
  const sent: Headers = { ...requestHeaders };
  delete sent["if-none-match"];
  if (entry.etag) sent["if-none-match"] = entry.etag;
  const originResponse = await fetchOrigin(origin, "GET", path, sent, body);
  if (originResponse.status === 304) {
    if (!cache.refresh(entry, originResponse, now)) {
      cache.remove(path, entry);
      answerFromResponse(response, originResponse, "REVALIDATED");
      return;
    }
    const status = clientTagMatches(requestHeaders["if-none-match"], entry.etag) ? 304 : 200;
    answerFromEntry(response, entry, status, "REVALIDATED", now);
    return;
  }
  if (originResponse.status === 200) {
    const stored = cache.store(path, requestHeaders, originResponse, now);
    if (stored) {
      answerFromEntry(response, stored, 200, "REVALIDATED", now);
    } else {
      answerFromResponse(response, originResponse, "REVALIDATED");
    }
    return;
  }
  answerFromResponse(response, originResponse, "REVALIDATED");
}

export async function handle(
  request: IncomingMessage,
  response: ServerResponse,
  origin: Origin,
  cache: Cache,
  inFlight: InFlight,
): Promise<void> {
  const method = (request.method ?? "GET").toUpperCase();
  const path = request.url ?? "/";
  const requestHeaders = normalizeHeaders(request.headers);
  const now = Date.now();
  const cacheControl = directives(requestHeaders["cache-control"]);
  const bypass = method !== "GET" || cacheControl.has("no-store");
  const body = bypass ? await readBody(request) : Buffer.from("");

  if (bypass) {
    const originResponse = await fetchOrigin(origin, method, path, requestHeaders, body);
    if (isInvalidating(method, originResponse.status)) cache.invalidate(path);
    answerFromResponse(response, originResponse, "BYPASS");
    return;
  }

  const noCache =
    cacheControl.has("no-cache") || (requestHeaders["pragma"] ?? "").toLowerCase().includes("no-cache");
  const entry = cache.find(path, requestHeaders);

  if (entry && !noCache && fresh(entry, now)) {
    const status = clientTagMatches(requestHeaders["if-none-match"], entry.etag) ? 304 : 200;
    answerFromEntry(response, entry, status, "HIT", now);
    return;
  }

  if (entry) {
    await revalidate(response, origin, cache, path, requestHeaders, entry, body, now);
    return;
  }

  const key = flightKey(path, requestHeaders);
  const shared = inFlight.get(key);
  if (shared) {
    const originResponse = await shared;
    const stored = cache.find(path, requestHeaders);
    if (stored && fresh(stored, Date.now())) {
      answerFromEntry(response, stored, 200, "HIT", Date.now());
    } else {
      answerFromResponse(response, originResponse, "MISS");
    }
    return;
  }

  const flight = fetchOrigin(origin, "GET", path, requestHeaders, body);
  inFlight.set(key, flight);
  let originResponse: Response;
  try {
    originResponse = await flight;
  } finally {
    inFlight.delete(key);
  }
  cache.store(path, requestHeaders, originResponse, Date.now());
  // A MISS carries no Age, also when the answer was just stored: it is the
  // origin's answer, not one this proxy kept.
  answerFromResponse(response, originResponse, "MISS");
}
