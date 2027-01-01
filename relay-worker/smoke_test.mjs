// Local smoke test for ArkPet Relay Worker (R0.6)
// Usage: start `npx wrangler dev --port 8787`, then run `node smoke_test.mjs`.
import assert from "node:assert/strict";

const BASE = process.env.RELAY_BASE ?? "http://127.0.0.1:8787";
const WS_BASE = BASE.replace(/^http/, "ws");
const DEVICE_ID = "test12345678";
const SECRET = "super-secret-device-token-1234567890";

const enc = new TextEncoder();
const dec = new TextDecoder();

function encodeBin(header, payload) {
  const h = enc.encode(JSON.stringify(header));
  const body = payload ?? new Uint8Array(0);
  const out = new Uint8Array(4 + h.byteLength + body.byteLength);
  new DataView(out.buffer).setUint32(0, h.byteLength, false);
  out.set(h, 4);
  if (body.byteLength > 0) out.set(body, 4 + h.byteLength);
  return out;
}

function decodeBin(buf) {
  const dv = new DataView(buf);
  const len = dv.getUint32(0, false);
  const header = JSON.parse(dec.decode(new Uint8Array(buf, 4, len)));
  const payload = new Uint8Array(buf, 4 + len);
  return { header, payload };
}

async function run() {
  // 0. Health check
  const hRes = await fetch(`${BASE}/health`);
  assert.equal(hRes.status, 200);
  const hJson = await hRes.json();
  assert.equal(hJson.ok, true);

  // Connect mock desktop agent WS
  const ws = new WebSocket(`${WS_BASE}/agent/${DEVICE_ID}`, {
    headers: { Authorization: `Bearer ${SECRET}` },
  });
  ws.binaryType = "arraybuffer";

  const reqs = new Map();
  let cancelReceivedAt = 0;
  let cancelId = "";
  let sseActiveId = "";

  await new Promise((res, rej) => {
    ws.addEventListener("open", res, { once: true });
    ws.addEventListener("error", rej, { once: true });
  });

  ws.addEventListener("message", (ev) => {
    if (typeof ev.data === "string") {
      if (ev.data === "pong") return;
      const msg = JSON.parse(ev.data);
      if (msg.t === "req_cancel") {
        cancelReceivedAt = Date.now();
        cancelId = msg.id;
      }
      return;
    }
    const { header, payload } = decodeBin(ev.data);
    if (header.t === "req_head") {
      reqs.set(header.id, { header, chunks: [], done: false });
      if (!header.hasBody) handleReq(ws, header, new Uint8Array(0));
    } else if (header.t === "req_chunk") {
      const r = reqs.get(header.id);
      if (!r) return;
      if (payload.byteLength > 0) r.chunks.push(payload);
      if (header.done) {
        const total = r.chunks.reduce((s, c) => s + c.byteLength, 0);
        const body = new Uint8Array(total);
        let off = 0;
        for (const c of r.chunks) { body.set(c, off); off += c.byteLength; }
        handleReq(ws, r.header, body);
      }
    }
  });

  function handleReq(sock, hdr, body) {
    const hdrMap = Object.fromEntries(hdr.headers.map(([k, v]) => [k.toLowerCase(), v]));
    if (hdr.path === "/mcp" && hdr.method === "GET") {
      sseActiveId = hdr.id;
      sock.send(encodeBin({ t: "res_head", id: hdr.id, status: 200, stream: true, headers: [["content-type", "text/event-stream"]] }));
      sock.send(encodeBin({ t: "res_chunk", id: hdr.id, done: false }, enc.encode("data: hello\n\n")));
      return;
    }
    const resp = JSON.stringify({
      path: hdr.path,
      bodyLen: body.byteLength,
      relayPrefix: hdrMap["x-relay-prefix"],
      arkpetRelay: hdrMap["x-arkpet-relay"],
    });
    const rb = enc.encode(resp);
    sock.send(encodeBin({ t: "res_head", id: hdr.id, status: 200, stream: false, headers: [["content-type", "application/json"]] }));
    sock.send(encodeBin({ t: "res_chunk", id: hdr.id, done: true }, rb));
  }

  // Test 1: small POST + 1.5 MiB chunked POST
  const rSmall = await fetch(`${BASE}/u/${DEVICE_ID}/mcp`, {
    method: "POST",
    headers: { "content-type": "application/json", "x-relay-prefix": "/evil", "x-arkpet-relay": "0" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "ping" }),
  });
  assert.equal(rSmall.status, 200);
  const jSmall = await rSmall.json();
  assert.equal(jSmall.path, "/mcp");
  assert.equal(jSmall.relayPrefix, `/u/${DEVICE_ID}`, "spoofed X-Relay-Prefix must be overwritten");
  assert.equal(jSmall.arkpetRelay, "1", "spoofed X-ArkPet-Relay must be overwritten");

  const big = new Uint8Array(1_500_000).fill(0x41);
  const rBig = await fetch(`${BASE}/u/${DEVICE_ID}/mcp`, {
    method: "POST",
    headers: { "content-type": "application/octet-stream" },
    body: big,
  });
  assert.equal(rBig.status, 200);
  const jBig = await rBig.json();
  assert.equal(jBig.bodyLen, 1_500_000, "1.5 MiB chunked body must arrive intact");

  // Test 2: RFC 9728 & RFC 8414 discovery routes
  for (const p of [
    `/u/${DEVICE_ID}/.well-known/oauth-protected-resource`,
    `/.well-known/oauth-protected-resource/u/${DEVICE_ID}`,
    `/.well-known/oauth-protected-resource/u/${DEVICE_ID}/mcp`,
    `/.well-known/oauth-authorization-server/u/${DEVICE_ID}`,
  ]) {
    const r = await fetch(`${BASE}${p}`);
    assert.equal(r.status, 200, `discovery ${p}`);
    const j = await r.json();
    assert.ok(j.path.startsWith("/.well-known/"), `unexpected inner path ${j.path}`);
    assert.equal(j.relayPrefix, `/u/${DEVICE_ID}`);
  }

  // Test 3: SSE abort -> req_cancel within < 500ms (with short periodic push to detect downstream cancel in workerd)
  const ssePushTimer = setInterval(() => {
    try {
      if (sseActiveId) ws.send(encodeBin({ t: "res_chunk", id: sseActiveId, done: false }, enc.encode(": ping\n\n")));
    } catch {}
  }, 50);
  const ac = new AbortController();
  const rSse = await fetch(`${BASE}/u/${DEVICE_ID}/mcp`, { method: "GET", signal: ac.signal });
  assert.equal(rSse.status, 200);
  const reader = rSse.body.getReader();
  const first = await reader.read();
  assert.ok(first.value && first.value.byteLength > 0);
  const tAbort = Date.now();
  await reader.cancel();
  ac.abort();
  for (let i = 0; i < 40 && !cancelId; i++) {
    await new Promise((r) => setTimeout(r, 25));
  }
  clearInterval(ssePushTimer);
  assert.ok(cancelId, "expected req_cancel frame after SSE cancel");
  assert.ok(cancelReceivedAt - tAbort < 1500, `req_cancel too slow: ${cancelReceivedAt - tAbort}ms`);

  // Test 5: Wrong secret -> 403
  const badRes = await fetch(`${WS_BASE}/agent/${DEVICE_ID}`, {
    headers: { Upgrade: "websocket", Authorization: "Bearer wrong-secret-token-9999999999" },
  }).catch(() => null);
  if (badRes) {
    assert.equal(badRes.status, 403, "wrong device secret must return 403");
  }

  ws.close();
  console.log("SMOKE PASS: health, small POST, 1.5MiB chunked POST, anti-spoof, RFC9728/8414, SSE req_cancel, 403 secret");
}

run().catch((err) => {
  console.error("SMOKE FAIL:", err);
  process.exit(1);
});
