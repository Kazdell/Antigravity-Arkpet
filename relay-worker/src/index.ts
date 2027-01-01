export { DeviceRelayDO } from "./device_do";

export interface Env {
  DEVICE_RELAY: DurableObjectNamespace;
}

const DEVICE_ID_RE = /^[a-zA-Z0-9_-]{8,64}$/;

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json; charset=utf-8" },
  });
}

function forwardToDo(
  env: Env,
  req: Request,
  deviceId: string,
  innerPath: string,
): Promise<Response> {
  if (!DEVICE_ID_RE.test(deviceId)) {
    return Promise.resolve(jsonResponse({ error: "Invalid device id" }, 400));
  }
  const url = new URL(req.url);
  const target = new URL(req.url);
  target.pathname = innerPath.startsWith("/") ? innerPath : `/${innerPath}`;
  target.search = url.search;

  // Anti-spoof: always strip client-supplied relay headers before injecting trusted values.
  const headers = new Headers(req.headers);
  headers.delete("x-relay-prefix");
  headers.delete("x-arkpet-relay");
  headers.set("x-arkpet-relay", "1");
  headers.set("x-relay-prefix", `/u/${deviceId}`);
  headers.set("x-forwarded-proto", "https");
  const cfIp = headers.get("cf-connecting-ip");
  if (cfIp && !headers.get("x-forwarded-for")) {
    headers.set("x-forwarded-for", cfIp);
  }

  const stub = env.DEVICE_RELAY.get(env.DEVICE_RELAY.idFromName(deviceId));
  return stub.fetch(new Request(target.toString(), { method: req.method, headers, body: req.body, redirect: "manual" }));
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    const { pathname } = url;

    if (pathname === "/health" && (req.method === "GET" || req.method === "HEAD")) {
      return jsonResponse({ ok: true, service: "arkpet-relay" }, 200);
    }

    // Desktop outbound WebSocket upgrade: GET /agent/:deviceId
    if (pathname.startsWith("/agent/")) {
      const deviceId = pathname.slice("/agent/".length).split("/")[0] ?? "";
      if (!DEVICE_ID_RE.test(deviceId)) {
        return jsonResponse({ error: "Invalid device id" }, 400);
      }
      if (req.headers.get("upgrade")?.toLowerCase() !== "websocket") {
        return jsonResponse({ error: "WebSocket upgrade required" }, 426);
      }
      const stub = env.DEVICE_RELAY.get(env.DEVICE_RELAY.idFromName(deviceId));
      return stub.fetch(req);
    }

    // RFC 9728 / RFC 8414 discovery: GET /.well-known/:name/u/:deviceId[/mcp...]
    const wkMatch = /^\/\.well-known\/([^/]+)\/u\/([^/]+)(?:\/.*)?$/.exec(pathname);
    if (wkMatch) {
      const [, name, deviceId] = wkMatch;
      return forwardToDo(env, req, deviceId, `/.well-known/${name}`);
    }

    // Public MCP & OAuth routes: ALL /u/:deviceId/*
    const uMatch = /^\/u\/([^/]+)(\/.*)?$/.exec(pathname);
    if (uMatch) {
      const [, deviceId, rest] = uMatch;
      return forwardToDo(env, req, deviceId, rest && rest.length > 0 ? rest : "/");
    }

    return jsonResponse({ error: "Not found" }, 404);
  },
};
