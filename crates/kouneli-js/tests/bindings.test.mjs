// The JavaScript bindings under Node, through the JavaScript wasm-bindgen
// writes for `kouneli-js` (D140): two browser nodes joined by the test pipe,
// reached only through the classes a page would use. `just js-test` builds
// them and passes the module's path in KOUNELI_JS.

import assert from "node:assert/strict";
import { createRequire } from "node:module";
import { test } from "node:test";

const { KouneliNode } = createRequire(import.meta.url)(process.env.KOUNELI_JS);

const ASPECT = "ithrane.zone";

/** Waits up to `ms` for `done`, looking every 10 ms. */
async function until(done, ms = 5_000) {
  const end = Date.now() + ms;
  while (!done()) {
    assert.ok(Date.now() < end, "timed out");
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
}

/** Rejects with a KouneliError of `kind`. */
async function rejectsWith(promise, kind) {
  await assert.rejects(promise, (e) => e.name === "KouneliError" && e.kind === kind);
}

function throwsWith(call, kind) {
  assert.throws(call, (e) => e.name === "KouneliError" && e.kind === kind);
}

/** Two nodes, `b` subscribed to ASPECT, joined, each knowing the other's path. */
async function pair(t, bOptions) {
  const a = KouneliNode.start();
  const b = KouneliNode.start(bOptions);
  t.after(() => [a, b].forEach((node) => node.free()));
  const stream = b.network().subscribe(ASPECT);
  const to = b.register(ASPECT);
  const back = a.register(ASPECT);
  a.join(b);
  await until(() => a.knowsPath(to) && b.knowsPath(back));
  return { a, b, stream, to, back };
}

test("a message reaches the other node, and its receipt says delivered", async (t) => {
  const { a, stream, to } = await pair(t);
  assert.equal(a.connection, "open");
  const payload = new Uint8Array([1, 2, 3]);
  const receipt = await a.network().send(to, "sync", payload);
  assert.equal(await receipt.delivered(), "delivered");
  assert.equal(receipt.delivery(), "delivered");
  const message = await stream.recv();
  assert.deepEqual(message.payload, payload);
  assert.equal(message.class, "sync");
  assert.equal(message.from, undefined, "single packets are anonymous");
  assert.equal(stream.tryRecv(), undefined);
  assert.ok(a.status().framesSent > 0 && a.status().framesReceived > 0);
});

test("bad arguments and §12's errors come as errors with a kind", async (t) => {
  const { a, to } = await pair(t);
  const network = a.network();
  const max = network.maxPayload(to);
  assert.ok(Number.isInteger(max) && max > 0);
  await assert.rejects(network.send(to, "bulk", new Uint8Array(max + 1)), (e) => {
    return e.kind === "payload_too_large" && e.max === max;
  });
  await rejectsWith(network.send(to, "Bulk", new Uint8Array(1)), "invalid_input");
  await rejectsWith(network.send(new Uint8Array(15), "bulk", new Uint8Array(1)), "invalid_input");
  await rejectsWith(network.sendWith(to, "bulk", new Uint8Array(1), -1), "invalid_input");
  // Only a Uint8Array and a whole number: wasm-bindgen would wrap an array's
  // numbers, zero a string's characters, and throw on a missing number.
  await rejectsWith(network.send([...to], "bulk", new Uint8Array(1)), "invalid_input");
  await rejectsWith(network.send("x".repeat(16), "bulk", new Uint8Array(1)), "invalid_input");
  await rejectsWith(network.send(to, "bulk", [300]), "invalid_input");
  await rejectsWith(network.sendWith(to, "bulk", new Uint8Array(1), undefined), "invalid_input");
  await rejectsWith(network.sendWith(to, "bulk", new Uint8Array(1), 1n), "invalid_input");
  await rejectsWith(network.send(to, 3, new Uint8Array(1)), "invalid_input");
  throwsWith(() => network.maxPayload(new Uint8Array(17)), "invalid_input");
  throwsWith(() => a.register("not an aspect!"), "invalid_aspect");
  throwsWith(() => network.subscribe("not an aspect!"), "invalid_aspect");
  throwsWith(() => a.connect("not a url"), "url");
  throwsWith(() => network.forgetGroup(new Uint8Array(4)), "invalid_input");
  throwsWith(() => KouneliNode.start({ inboundCapacity: 0 }), "invalid_input");
  throwsWith(() => KouneliNode.start({ inboundCapacity: 1.5 }), "invalid_input");
});

test("a full stream drops what arrives and counts it", async (t) => {
  const { a, stream, to } = await pair(t, { inboundCapacity: 1 });
  for (const byte of [1, 2, 3]) {
    await a.network().send(to, "bulk", new Uint8Array([byte]));
  }
  await until(() => stream.queued + stream.dropped === 3);
  assert.equal(stream.queued, 1);
  assert.equal(stream.dropped, 2);
});

test("a group has the same id on both nodes and sends to the other member", async (t) => {
  const { a, b, to, back } = await pair(t);
  const id = a.network().defineGroup([to, back]);
  assert.deepEqual(b.network().defineGroup([back, to]), id);
  const receipt = await a.network().sendGroup(id, "consensus", new Uint8Array([9]));
  const members = receipt.members();
  assert.equal(members.length, 1);
  assert.deepEqual(members[0].destination, to);
  assert.equal(members[0].error, undefined);
  assert.deepEqual(await receipt.delivered(), {
    delivered: 1,
    unconfirmed: 0,
    pending: 0,
    notSent: 0,
  });
  throwsWith(() => a.network().defineGroup([]), "empty");
  throwsWith(() => a.network().defineGroup([new Uint8Array(3)]), "invalid_input");
  throwsWith(() => a.network().defineGroup(["not bytes"]), "invalid_input");
  a.network().forgetGroup(id);
  await rejectsWith(a.network().sendGroup(id, "bulk", new Uint8Array(1)), "unknown_group");
});

test("announces carry their data to a node listening for them", async (t) => {
  const a = KouneliNode.start();
  const b = KouneliNode.start();
  t.after(() => [a, b].forEach((node) => node.free()));
  const heard = a.network().announces(ASPECT);
  const data = new Uint8Array([7, 7]);
  b.network().setAnnounceData(ASPECT, data);
  const to = b.register(ASPECT);
  a.join(b);
  const announce = await heard.recv();
  assert.deepEqual(announce.destination, to);
  assert.deepEqual(announce.identity, b.network().localIdentity());
  assert.deepEqual(announce.data, data);
  assert.equal(heard.queued, 0);
  assert.equal(heard.dropped, 0);
  assert.ok(Number.isInteger(announce.emissionTime) && announce.emissionTime > 1_700_000_000);
  throwsWith(() => b.network().setAnnounceData(ASPECT, new Uint8Array(4_096)), "too_large");
  assert.equal(a.network().linkQuality(b.network().localIdentity()), undefined);
  throwsWith(() => a.network().linkQuality(new Uint8Array(2)), "invalid_input");
});

test("a held send goes out when its destination appears", async (t) => {
  const a = KouneliNode.start();
  const b = KouneliNode.start();
  t.after(() => [a, b].forEach((node) => node.free()));
  const stream = b.network().subscribe(ASPECT);
  const to = b.register(ASPECT);
  const receipt = await a.network().sendWith(to, "payment", new Uint8Array([4]), 60_000);
  assert.equal(receipt.delivery(), "pending");
  a.join(b);
  assert.equal(await receipt.delivered(), "delivered");
  assert.deepEqual((await stream.recv()).payload, new Uint8Array([4]));
});

test("what came from a node keeps it running once the node object is freed", async (t) => {
  const a = KouneliNode.start();
  const b = KouneliNode.start();
  t.after(() => b.free());
  const stream = b.network().subscribe(ASPECT);
  const to = b.register(ASPECT);
  a.join(b);
  await until(() => a.knowsPath(to));
  const network = a.network();
  a.free();
  const receipt = await network.send(to, "sync", new Uint8Array([8]));
  assert.equal(await receipt.delivered(), "delivered");
  assert.deepEqual((await stream.recv()).payload, new Uint8Array([8]));
});

test("a stopped node ends what waits on it", async (t) => {
  const a = KouneliNode.start();
  t.after(() => a.free());
  const nowhere = new Uint8Array(16).fill(5);
  const receipt = await a.network().sendWith(nowhere, "payment", new Uint8Array([1]), 60_000);
  assert.equal(receipt.delivery(), "pending");
  const stream = a.network().subscribe(ASPECT);
  const waiting = stream.recv();
  a.shutdown();
  assert.equal(a.isStopped, true);
  assert.equal(await receipt.delivered(), "unconfirmed");
  assert.equal(await waiting, undefined);
  await rejectsWith(a.network().send(nowhere, "bulk", new Uint8Array(1)), "closed");
  throwsWith(() => a.connect("ws://127.0.0.1:9/"), "closed");
  assert.equal(a.connection, "none");
});

test("a kept identity needs a browser's storage, and checks its arguments first", async (t) => {
  // Node has no IndexedDB or Web Locks; `just browser-test` covers them.
  await rejectsWith(KouneliNode.startKept("main"), "no_storage");
  await rejectsWith(KouneliNode.startKept("main", { wait: true }), "no_storage");
  await rejectsWith(KouneliNode.startKept(""), "invalid_name");
  await rejectsWith(KouneliNode.startKept("a".repeat(65)), "invalid_name");
  await rejectsWith(KouneliNode.startKept("main", { wait: "yes" }), "invalid_input");
  await rejectsWith(KouneliNode.startKept("main", { inboundCapacity: 0 }), "invalid_input");
  const a = KouneliNode.start();
  t.after(() => a.free());
  assert.equal(a.storagePersisted, undefined);
  assert.equal(a.status().emissionWritesFailed, 0);
});
