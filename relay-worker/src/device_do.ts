import { DurableObject } from "cloudflare:workers";
import type { Env } from "./index";

const MAX_PENDING = 32;
const MAX_BODY_BYTES = 2 * 1024 * 1024;
const CHUNK_BYTES = 64 * 1024;
const HEAD_TIMEOUT_MS = 25_000;
const BODY_IDLE_TIMEOUT_MS = 30_000;
const SSE_MAX_DURATION_MS = 90_000;
const SSE_IDLE_TIMEOUT_MS = 45_000;
const MAX_SSE_QUEUED_BYTES = 1 * 1024 * 1024;
const MAX_BODY_QUEUED_BYTES = 2 * 1024 * 1024;
const MAX_RESP_HEADERS = 64;
const MAX_RESP_HEADER_BYTES = 32 * 1024;
const AUTH_FAIL_LIMIT = 10;
const AUTH_FAIL_WINDOW_MS = 10_000;

const HOP_BY_HOP = new Set([
  "connection",
  "keep-alive",
  "transfer-encoding",
  "upgrade",
  "te",
  "trailer",
  "proxy-connection",
  "host",
]);

interface PendingEntry {
  resolveHead: (resp: Response) => void;
  headSettled: boolean;
  controller: ReadableStreamDefaultController<Uint8Array> | null;
  closed: boolean;
  isStream: boolean;
  queuedBytes: number;
  headTimer: ReturnType<typeof setTimeout> | null;
  bodyIdleTimer: ReturnType<typeof setTimeout> | null;
  sseMaxTimer: ReturnType<typeof setTimeout> | null;
  sseIdleTimer: ReturnType<typeof setTimeout> | null;
  cancelAgent: () => void;
}

const enc = new TextEncoder();
const dec = new TextDecoder();

function encodeBinaryFrame(header: Record<string, unknown>, payload?: Uint8Array): ArrayBuffer {
  const hdrBytes = enc.encode(JSON.stringify(header));
  const bodyLen = payload ? payload.byteLength : 0;
  const buf = new ArrayBuffer(4 + hdrBytes.byteLength + bodyLen);
  const view = new DataView(buf);
  view.setUint32(0, hdrBytes.byteLength, false);
  const out = new Uint8Array(buf);
  out.set(hdrBytes, 4);
  if (payload && bodyLen > 0) {
    out.set(payload, 4 + hdrBytes.byteLength);
  }
  return buf;
}

function decodeBinaryFrame(buf: ArrayBuffer): { header: Record<string, unknown>; payload: Uint8Array } | null {
  if (buf.byteLength < 4) return null;
  const view = new DataView(buf);
  const hdrLen = view.getUint32(0, false);
  if (hdrLen === 0 || 4 + hdrLen > buf.byteLength) return null;
  try {
    const hdrText = dec.decode(new Uint8Array(buf, 4, hdrLen));
    const header = JSON.parse(hdrText) as Record<string, unknown>;
    const payload = new Uint8Array(buf, 4 + hdrLen);
    return { header, payload };
  } catch {
    return null;
  }
}

async function sha256Hex(input: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", enc.encode(input));
  return [...new Uint8Array(digest)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

function timingSafeEqualHex(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i++) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

function jsonError(error: string, status: number): Response {
  return new Response(JSON.stringify({ error }), {
    status,
    headers: { "content-type": "application/json; charset=utf-8" },
  });
}

export class DeviceRelayDO extends DurableObject<Env> {
  private pending = new Map<string, PendingEntry>();
  private failedAuthCount = 0;
  private failedAuthWindowStart = 0;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.ctx.setWebSocketAutoResponse(new WebSocketRequestResponsePair("ping", "pong"));
    this.ctx.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS auth (id INTEGER PRIMARY KEY CHECK (id = 1), secret_hash TEXT NOT NULL)",
    );
  }

  private clearTimers(entry: PendingEntry): void {
    if (entry.headTimer !== null) {
      clearTimeout(entry.headTimer);
      entry.headTimer = null;
    }
    if (entry.bodyIdleTimer !== null) {
      clearTimeout(entry.bodyIdleTimer);
      entry.bodyIdleTimer = null;
    }
    if (entry.sseMaxTimer !== null) {
      clearTimeout(entry.sseMaxTimer);
      entry.sseMaxTimer = null;
    }
    if (entry.sseIdleTimer !== null) {
      clearTimeout(entry.sseIdleTimer);
      entry.sseIdleTimer = null;
    }
  }

  private finishEntry(id: string, errStatus?: number, errMsg?: string): void {
    const entry = this.pending.get(id);
    if (!entry) return;
    this.pending.delete(id);
    this.clearTimers(entry);
    if (!entry.headSettled) {
      entry.headSettled = true;
      entry.resolveHead(jsonError(errMsg ?? "Relay stream closed", errStatus ?? 502));
    }
    if (!entry.closed && entry.controller) {
      entry.closed = true;
      try {
        entry.controller.close();
      } catch {
        // stream already closed/cancelled
      }
    }
  }

  private sendCancel(ws: WebSocket | undefined, id: string): void {
    if (!ws) return;
    try {
      ws.send(JSON.stringify({ t: "req_cancel", id }));
    } catch {
      // socket already closed
    }
  }

  private async handleAgentUpgrade(req: Request): Promise<Response> {
    const now = Date.now();
    if (now - this.failedAuthWindowStart >= AUTH_FAIL_WINDOW_MS) {
      this.failedAuthWindowStart = now;
      this.failedAuthCount = 0;
    }
    if (this.failedAuthCount > AUTH_FAIL_LIMIT) {
      return jsonError("Too many failed authentication attempts", 429);
    }

    const auth = req.headers.get("authorization") ?? "";
    const match = /^Bearer\s+(\S+)$/i.exec(auth.trim());
    const secret = match?.[1] ?? "";
    if (secret.length < 16) {
      this.failedAuthCount++;
      return jsonError("Missing or invalid device secret", 401);
    }
    const hash = await sha256Hex(secret);
    const rows = this.ctx.storage.sql.exec<{ secret_hash: string }>(
      "SELECT secret_hash FROM auth WHERE id = 1",
    ).toArray();
    if (rows.length === 0) {
      this.ctx.storage.sql.exec("INSERT INTO auth (id, secret_hash) VALUES (1, ?)", hash);
    } else if (!timingSafeEqualHex(rows[0].secret_hash, hash)) {
      this.failedAuthCount++;
      return jsonError("Device secret mismatch", 403);
    }

    for (const oldWs of this.ctx.getWebSockets("agent")) {
      try {
        oldWs.close(1000, "replaced");
      } catch {
        // ignore close errors
      }
    }

    const pair = new WebSocketPair();
    const [client, server] = Object.values(pair);
    this.ctx.acceptWebSocket(server, ["agent"]);
    return new Response(null, { status: 101, webSocket: client });
  }

  async fetch(req: Request): Promise<Response> {
    if (req.headers.get("upgrade")?.toLowerCase() === "websocket") {
      return this.handleAgentUpgrade(req);
    }
    if (this.pending.size >= MAX_PENDING) {
      return jsonError("Relay busy", 503);
    }
    const ws = this.ctx.getWebSockets("agent")[0];
    if (!ws) {
      return jsonError("ArkPet desktop offline", 503);
    }
    const clHeader = req.headers.get("content-length");
    if (clHeader !== null) {
      const cl = Number(clHeader);
      if (Number.isFinite(cl) && cl > MAX_BODY_BYTES) {
        return jsonError("Payload too large", 413);
      }
    }

    const url = new URL(req.url);
    const id = crypto.randomUUID();
    const reqHeaders: [string, string][] = [];
    for (const [k, v] of req.headers.entries()) {
      const lk = k.toLowerCase();
      if (!HOP_BY_HOP.has(lk) && lk !== "accept-encoding") {
        reqHeaders.push([k, v]);
      }
    }
    reqHeaders.push(["host", url.host]);

    const hasBody = req.body !== null && req.method !== "GET" && req.method !== "HEAD";

    let resolveHead!: (resp: Response) => void;
    const headPromise = new Promise<Response>((res) => {
      resolveHead = res;
    });

    const entry: PendingEntry = {
      resolveHead,
      headSettled: false,
      controller: null,
      closed: false,
      isStream: false,
      queuedBytes: 0,
      headTimer: null,
      bodyIdleTimer: null,
      sseMaxTimer: null,
      sseIdleTimer: null,
      cancelAgent: () => this.sendCancel(ws, id),
    };
    entry.headTimer = setTimeout(() => {
      this.sendCancel(ws, id);
      this.finishEntry(id, 504, "ArkPet desktop timed out");
    }, HEAD_TIMEOUT_MS);
    this.pending.set(id, entry);

    try {
      ws.send(
        encodeBinaryFrame({
          t: "req_head",
          id,
          method: req.method,
          path: url.pathname,
          query: url.search.startsWith("?") ? url.search.slice(1) : url.search,
          headers: reqHeaders,
          hasBody,
        }),
      );
    } catch {
      this.finishEntry(id, 502, "Failed to send request to desktop");
      return headPromise;
    }

    if (hasBody && req.body) {
      const reader = req.body.getReader();
      let total = 0;
      try {
        while (true) {
          if (entry.closed || !this.pending.has(id)) {
            await reader.cancel().catch(() => {});
            return headPromise;
          }
          const { done, value } = await reader.read();
          if (entry.closed || !this.pending.has(id)) {
            await reader.cancel().catch(() => {});
            return headPromise;
          }
          if (done) {
            ws.send(encodeBinaryFrame({ t: "req_chunk", id, done: true }));
            break;
          }
          total += value.byteLength;
          if (total > MAX_BODY_BYTES) {
            await reader.cancel();
            this.sendCancel(ws, id);
            this.finishEntry(id, 413, "Payload too large");
            return headPromise;
          }
          for (let off = 0; off < value.byteLength; off += CHUNK_BYTES) {
            const slice = value.subarray(off, Math.min(off + CHUNK_BYTES, value.byteLength));
            ws.send(encodeBinaryFrame({ t: "req_chunk", id, done: false }, slice));
          }
        }
      } catch {
        this.sendCancel(ws, id);
        this.finishEntry(id, 502, "Failed while streaming request body");
      }
    }

    return headPromise;
  }

  private armBodyIdleTimer(id: string, entry: PendingEntry): void {
    if (entry.bodyIdleTimer !== null) {
      clearTimeout(entry.bodyIdleTimer);
    }
    entry.bodyIdleTimer = setTimeout(() => {
      entry.cancelAgent();
      this.finishEntry(id);
    }, BODY_IDLE_TIMEOUT_MS);
  }

  private armSseTimers(id: string, entry: PendingEntry): void {
    if (entry.sseMaxTimer === null) {
      entry.sseMaxTimer = setTimeout(() => {
        entry.cancelAgent();
        this.finishEntry(id);
      }, SSE_MAX_DURATION_MS);
    }
    if (entry.sseIdleTimer !== null) {
      clearTimeout(entry.sseIdleTimer);
    }
    entry.sseIdleTimer = setTimeout(() => {
      entry.cancelAgent();
      this.finishEntry(id);
    }, SSE_IDLE_TIMEOUT_MS);
  }

  async webSocketMessage(_ws: WebSocket, message: ArrayBuffer | string): Promise<void> {
    if (typeof message === "string") {
      try {
        const msg = JSON.parse(message) as Record<string, unknown>;
        if (msg.t === "res_err" && typeof msg.id === "string") {
          const status = typeof msg.status === "number" ? msg.status : 502;
          const text = typeof msg.msg === "string" ? msg.msg : "Desktop relay error";
          this.finishEntry(msg.id, status, text);
        }
      } catch {
        // ignore unknown text control messages
      }
      return;
    }

    const decoded = decodeBinaryFrame(message);
    if (!decoded) return;
    const { header, payload } = decoded;
    const id = typeof header.id === "string" ? header.id : "";
    const entry = this.pending.get(id);
    if (!entry) return;

    if (header.t === "res_head" && !entry.headSettled) {
      if (entry.headTimer !== null) {
        clearTimeout(entry.headTimer);
        entry.headTimer = null;
      }
      const status = header.status;
      if (typeof status !== "number" || !Number.isInteger(status) || status < 100 || status > 599) {
        entry.cancelAgent();
        this.finishEntry(id, 502, "Invalid response status from desktop");
        return;
      }
      const respHeaders = new Headers();
      if (Array.isArray(header.headers)) {
        let headerCount = 0;
        let headerBytes = 0;
        for (const pair of header.headers) {
          if (headerCount >= MAX_RESP_HEADERS) break;
          if (Array.isArray(pair) && typeof pair[0] === "string" && typeof pair[1] === "string") {
            if (HOP_BY_HOP.has(pair[0].toLowerCase())) continue;
            const pairBytes = pair[0].length + pair[1].length;
            if (headerBytes + pairBytes > MAX_RESP_HEADER_BYTES) break;
            respHeaders.append(pair[0], pair[1]);
            headerCount++;
            headerBytes += pairBytes;
          }
        }
      }
      const ct = (respHeaders.get("content-type") ?? "").toLowerCase();
      entry.isStream = header.stream === true || ct.includes("text/event-stream");
      const maxQueued = entry.isStream ? MAX_SSE_QUEUED_BYTES : MAX_BODY_QUEUED_BYTES;
      const { readable, writable } = new TransformStream<Uint8Array, Uint8Array>();
      const writer = writable.getWriter();
      const cancelNow = () => {
        if (entry.closed) return;
        entry.closed = true;
        this.clearTimers(entry);
        this.pending.delete(id);
        entry.cancelAgent();
        writer.abort().catch(() => {});
      };
      entry.controller = {
        enqueue: (chunk: Uint8Array) => {
          if (entry.closed) return;
          if (entry.queuedBytes + chunk.byteLength > maxQueued) {
            cancelNow();
            return;
          }
          entry.queuedBytes += chunk.byteLength;
          writer.write(chunk).then(
            () => {
              entry.queuedBytes = Math.max(0, entry.queuedBytes - chunk.byteLength);
            },
            () => {
              entry.queuedBytes = Math.max(0, entry.queuedBytes - chunk.byteLength);
              cancelNow();
            },
          );
        },
        close: () => {
          writer.close().catch(() => {});
        },
      } as ReadableStreamDefaultController<Uint8Array>;
      // Observe downstream cancellation via writable.close / writer.closed.
      writer.closed.catch(() => {
        cancelNow();
      });
      entry.headSettled = true;
      if (entry.isStream) {
        this.armSseTimers(id, entry);
      } else if (status !== 204 && status !== 304) {
        this.armBodyIdleTimer(id, entry);
      }
      const init: ResponseInit & { encodeBody?: "automatic" | "manual" } = {
        status,
        headers: respHeaders,
        ...(respHeaders.has("content-encoding") ? { encodeBody: "manual" } : {}),
      };
      entry.resolveHead(new Response(status === 204 || status === 304 ? null : readable, init));
      if (status === 204 || status === 304) {
        this.finishEntry(id);
      }
    } else if (header.t === "res_chunk") {
      if (entry.isStream) {
        this.armSseTimers(id, entry);
      } else {
        this.armBodyIdleTimer(id, entry);
      }
      if (payload.byteLength > 0 && !entry.closed && entry.controller) {
        try {
          entry.controller.enqueue(payload.slice());
        } catch {
          entry.closed = true;
          entry.cancelAgent();
          this.finishEntry(id);
          return;
        }
      }
      if (header.done === true) {
        this.finishEntry(id);
      }
    }
  }

  async webSocketClose(ws: WebSocket): Promise<void> {
    if (this.ctx.getWebSockets("agent")[0] !== ws) return;
    for (const id of [...this.pending.keys()]) {
      this.finishEntry(id, 502, "ArkPet desktop disconnected");
    }
  }

  async webSocketError(ws: WebSocket): Promise<void> {
    if (this.ctx.getWebSockets("agent")[0] !== ws) return;
    for (const id of [...this.pending.keys()]) {
      this.finishEntry(id, 502, "ArkPet desktop WebSocket error");
    }
  }
}
