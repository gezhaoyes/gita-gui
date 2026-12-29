import { computed, reactive, ref } from "vue";
import { api, rowKey, type RemoteCheck, type RepoRow } from "./api";
import { allRows, loadAll, loadEnv, store } from "./store";

type Entry = { result?: RemoteCheck; time?: number; failed?: number; pushed?: boolean };
type Snapshot = { version: string; entries: Entry[] };
const storageKey = "remote-sync-v1";

export function label(result?: RemoteCheck): string {
  if (!result) return "待检测";
  if (result.kind === "behind") return "落后 " + result.count;
  return { synced: "已同步", missing: "缺少分支", ahead: "远程领先",
    diverged: "已分叉", different: "提交不一致" }[result.kind];
}

export function annotate(row: RepoRow, entries: Entry[]): RepoRow {
  if (!entries.length) return row;
  const missing = entries.some(e => !e.failed && ["behind", "missing"].includes(e.result?.kind ?? ""));
  const warning = entries.some(e => e.failed || !["synced", "behind", "missing"].includes(e.result?.kind ?? ""));
  if (missing) return { ...row, remoteState: "missing", color: "red",
    reasons: ["部分推送地址缺少当前分支或提交", ...row.reasons] };
  if (warning) return { ...row, remoteState: "warning", color: row.color === "green" ? "yellow" : row.color,
    reasons: ["请检查各远程的同步状态", ...row.reasons] };
  // A direct check supersedes stale upstream counts and earlier push errors.
  return { ...row, remoteState: "synced", color: row.status?.dirty ? "yellow" : "green",
    reasons: row.status?.dirty ? ["有未提交的改动"] : [] };
}

export function needsPush(row: RepoRow): boolean {
  const s = row.status;
  if (!s?.branch || !s.remotes.length) return false;
  if (row.remoteState === "missing") return true;
  if (row.remoteState === "synced") return false;
  if (row.remoteState === "warning") return !!row.push_failed;
  return s.ahead > 0 || !s.upstream || s.upstream_gone || !!row.push_failed;
}

export function useRemoteSync() {
  const cache = reactive(new Map<string, Snapshot>());
  const checking = ref(false);
  try {
    for (const [key, snap] of JSON.parse(localStorage.getItem(storageKey) || "[]")) {
      if (Array.isArray(snap?.entries) && snap.entries.every((e: Entry) => e && typeof e === "object"))
        cache.set(key, snap);
    }
  } catch { cache.clear(); }

  function save() {
    try { localStorage.setItem(storageKey, JSON.stringify([...cache])); }
    catch { /* Storage unavailable, keep this session's results. */ }
  }

  // Never put remote URLs (which can include credentials) in localStorage.
  function version(r: RepoRow) {
    const config = store.config;
    return JSON.stringify([r.status?.branch, r.status?.oid, r.target_hash,
      r.env === "wsl" ? config?.wsl_distro : null, config?.gitea_site_hash, config?.platforms.ssh]);
  }
  function entries(r: RepoRow): Entry[] {
    const snap = cache.get(rowKey(r));
    return snap?.version === version(r) && snap.entries.length === r.push_urls.length ? snap.entries : [];
  }
  const rows = computed(() => allRows.value.map(r => annotate(r, entries(r))));

  async function refresh(one?: RepoRow) {
    if (checking.value) return;
    checking.value = true;
    try {
      if (one) await loadEnv(one.env);
      else await loadAll();
      const queue = allRows.value.filter(r => (!one || rowKey(one) === rowKey(r)) &&
        !store.envs[r.env].error && r.status?.branch && r.status.oid && r.push_urls.length);
      async function worker() {
        while (queue.length) {
          const r = queue.shift()!;
          const key = rowKey(r);
          const before = cache.get(key);
          const snap: Snapshot = { version: version(r), entries: [] };
          const old = entries(r);
          for (const [index, url] of r.push_urls.entries()) {
            try {
              const result = await api.checkRemote(r, url);
              snap.entries.push({ result, time: Date.now() });
            } catch {
              snap.entries.push({ ...old[index], failed: Date.now() });
            }
          }
          if (cache.get(key) === before) cache.set(key, snap);
        }
      }
      await Promise.all(Array.from({ length: 4 }, worker));
      save();
    } finally { checking.value = false; }
  }

  function pushed(r: RepoRow, ok: boolean) {
    if (!ok) cache.delete(rowKey(r));
    else cache.set(rowKey(r), { version: version(r), entries: r.push_urls.map(() =>
      ({ result: { kind: "synced" }, time: Date.now(), pushed: true })) });
    save();
  }
  return { rows, checking, refresh, entries, pushed };
}
