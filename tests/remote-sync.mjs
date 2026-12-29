// node --test tests/remote-sync.mjs (Node 24)
import { registerHooks } from "node:module";
import { test } from "node:test";
import assert from "node:assert/strict";

registerHooks({
  resolve(specifier, context, next) {
    return next(["./api", "./store"].includes(specifier) ? specifier + ".ts" : specifier, context);
  },
});
const { api } = await import("../src/api.ts");
const { loadAll } = await import("../src/store.ts");
const { useRemoteSync, needsPush } = await import("../src/remoteSync.ts");

test("manual checks, partial backup, failed retry and cache invalidation", async () => {
  const disk = new Map();
  globalThis.localStorage = { getItem: k => disk.get(k), setItem: (k,v) => disk.set(k,v) };
  const row = {
    env: "windows", path: "work", target_hash: "one", color: "green", reasons: [],
    push_urls: ["github", "gitea"], status: { oid: "a", branch: "main", upstream: "origin/main",
      ahead: 0, remotes: [{}] },
  };
  api.loadRepos = async env => ({ rows: env === "windows" ? [row, {...row, path: "other"}] : [] });
  let calls = 0;
  api.checkRemote = async (_, url) => {
    calls++;
    return url === "github" ? { kind: "synced" } : { kind: "behind", count: 2 };
  };
  const sync = useRemoteSync();
  await loadAll();
  assert.equal(calls, 0);
  await sync.refresh(row);
  assert.equal(calls, 2);
  assert.equal(sync.rows.value[0].color, "red");
  assert.deepEqual(sync.rows.value.filter(needsPush).map(r => r.path), ["work"]);
  const restored = useRemoteSync();
  await loadAll();
  assert.equal(calls, 2);
  assert.equal(restored.rows.value[0].color, "red");
  api.checkRemote = async () => { calls++; throw Error("offline"); };
  await restored.refresh();
  assert.equal(calls, 6);
  assert.ok(restored.entries(row)[1].failed);
  assert.equal(restored.entries(row)[1].result.count, 2);
  assert.equal(restored.rows.value.filter(needsPush).length, 0);
  restored.pushed(row, true);
  assert.equal(restored.rows.value[0].color, "green");
  assert.equal(calls, 6);
  assert.equal(restored.entries({...row, target_hash: "two"}).length, 0);
  row.status.oid = "b";
  await loadAll();
  assert.equal(restored.entries(row).length, 0);
  assert.equal(calls, 6);
});
