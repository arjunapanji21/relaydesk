import { BridgeClient } from "../src/bridgeClient";
import { parseQrPayload, newClientMsgId } from "../src/protocol";

let passed = 0, failed = 0;
function check(name: string, cond: boolean) {
  if (cond) { passed++; console.log("ok - " + name); }
  else { failed++; console.log("FAIL - " + name); }
}

// --- protocol ---
const qr = JSON.stringify({ v: 1, hostName: "RelayDesk", endpoints: ["http://192.168.1.15:47821/", "http://127.0.0.1:47821"], pairingCode: "ABCDEFGHJKMNPQRSTUVWXYZ23456789A" });
check("parseQrPayload valid", parseQrPayload(qr).hostName === "RelayDesk");
try { parseQrPayload('{"v":2}'); check("parseQrPayload rejects v2", false); } catch { check("parseQrPayload rejects v2", true); }
try { parseQrPayload('{"v":1,"hostName":"X","endpoints":[],"pairingCode":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}'); check("parseQrPayload rejects empty endpoints", false); } catch { check("parseQrPayload rejects empty endpoints", true); }
check("newClientMsgId shape", /^c-[0-9a-f]{16}$/.test(newClientMsgId()));

// --- fake WebSocket ---
class FakeWS {
  static instances: FakeWS[] = [];
  url: string;
  readyState = 0;
  sent: string[] = [];
  onopen: (() => void) | null = null;
  onmessage: ((e: { data: string }) => void) | null = null;
  onclose: (() => void) | null = null;
  onerror: (() => void) | null = null;
  constructor(url: string) { this.url = url; FakeWS.instances.push(this); }
  open() { this.readyState = 1; this.onopen?.(); }
  receive(text: string) { this.onmessage?.({ data: text }); }
  close() { this.readyState = 3; this.onclose?.(); }
  send(text: string) { this.sent.push(text); }
}
const mem = new Map<string, string>();
const storage = { getItem: (k: string) => mem.get(k) ?? null, setItem: (k: string, v: string) => { mem.set(k, v); }, removeItem: (k: string) => { mem.delete(k); } };

const fakeFetch = async (url: string, init?: { method?: string; body?: string }) => {
  const json = async () => {
    if (url.includes("/api/health")) {
      if (url.startsWith("http://192.168.1.15")) return { ok: true };
      return { ok: true };
    }
    if (url.includes("/api/pair/exchange")) return { deviceToken: "t".repeat(64), hostId: "host-1" };
    return {};
  };
  return { ok: true, json };
};

async function main() {
  // pair(): probes endpoints, exchanges code
  const client = new BridgeClient({}, (u) => new FakeWS(u) as unknown as WebSocket, storage);
  const paired = await client.pair(qr, "Test Phone", "android", fakeFetch as unknown as typeof fetch);
  check("pair returns hostId + token + endpoint", paired.hostId === "host-1" && paired.deviceToken.length === 64 && paired.endpoint === "http://192.168.1.15:47821");

  // connect(): snapshot on open, chat.send -> ack
  let snapshotSeen = false, ackSeen = false, statusSeen: string[] = [];
  const c2 = new BridgeClient({
    onState: (s) => statusSeen.push(s),
    onSnapshot: () => { snapshotSeen = true; },
    onAck: () => { ackSeen = true; },
  }, (u) => new FakeWS(u) as unknown as WebSocket, storage);
  c2.connect("http://127.0.0.1:47821", "t".repeat(64));
  const ws = FakeWS.instances[FakeWS.instances.length - 1];
  check("ws url uses ws:// + token", ws.url.startsWith("ws://127.0.0.1:47821/ws?token="));
  ws.open();
  ws.receive(JSON.stringify({ type: "sync.snapshot", threads: [], messages: [], workers: [], tunnels: [] }));
  check("snapshot handled", snapshotSeen);
  const ackP = c2.sendChat("c-abc", "thread-general", "@auto hello");
  check("chat.send frame sent", ws.sent.length === 1 && JSON.parse(ws.sent[0]).type === "chat.send");
  ws.receive(JSON.stringify({ type: "chat.ack", clientMsgId: "c-abc", serverMsgId: "msg-1", status: "queued" }));
  const ack = await ackP;
  check("ack resolves with serverMsgId", ack.serverMsgId === "msg-1" && ack.status === "queued" && ackSeen);

  // offline queue: send while disconnected, replay on reconnect
  const c3 = new BridgeClient({}, (u) => new FakeWS(u) as unknown as WebSocket, storage);
  const p3 = c3.sendChat("c-off", "thread-general", "@auto offline hello");
  check("offline send is queued", c3.pendingSends.some((p) => p.clientMsgId === "c-off"));
  check("pending persisted to storage", (storage.getItem("relayclient.pending_sends.v1") ?? "").includes("c-off"));
  c3.connect("http://127.0.0.1:47821", "t".repeat(64));
  const ws3 = FakeWS.instances[FakeWS.instances.length - 1];
  ws3.open();
  check("queued send replayed on connect", ws3.sent.length === 1 && JSON.parse(ws3.sent[0]).clientMsgId === "c-off");
  ws3.receive(JSON.stringify({ type: "chat.ack", clientMsgId: "c-off", serverMsgId: "msg-2", status: "queued" }));
  const ack3 = await p3;
  check("offline send acked after reconnect", ack3.serverMsgId === "msg-2" && c3.pendingSends.length === 0);

  console.log(`\n${passed} passed, ${failed} failed`);
  if (failed > 0) throw new Error(failed + " checks failed");
}
main();
