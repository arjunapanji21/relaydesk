# Shared protocol smoke test

`bridgeClient.test.ts` exercises the RelayClient bridge client
(`../src/bridgeClient.ts` + `../src/protocol.ts`) against a fake
WebSocket and a fake `fetch` — no live RelayDesk bridge needed.

Run it (from this directory, using the RelayDesk app's TypeScript):

```sh
RELAYDESK=../../apps/relaydesk
"$RELAYDESK/node_modules/.bin/tsc" bridgeClient.test.ts --ignoreConfig \
  --outDir out --module nodenext --target es2020 \
  --moduleResolution nodenext --skipLibCheck
node out/bridgeClient.test.js
```

Expected: `13 passed, 0 failed`. The test covers QR-payload parsing,
pairing (endpoint probe + code exchange), snapshot handling, `chat.send`
→ `chat.ack` matching, and offline queueing + replay on reconnect.
