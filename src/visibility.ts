import { computed, onScopeDispose, reactive, watch } from "vue";
import { api, errText, rowKey, type Env, type VisibilityMap, type Platforms, type RepoRow, type Site, type Visibility } from "./api";
import { allRows, store } from "./store";

interface Target {
  site: Site;
  owner: string;
  name: string;
  key: string;
}

interface Result {
  value?: Visibility;
  error?: string;
  time: number;
}

const cacheName = "repo-visibility-v1";
const parallelism = 4;

// 只把已识别的站点和仓库名交给 API，不保存带凭据的原始地址。
export function remoteTarget(raw: string, p: Platforms): Target | undefined {
  const scp = /^git@([^/:]+):(.+)$/i.exec(raw);
  let url: URL;
  try {
    url = new URL(scp ? "ssh://git@" + scp[1] + "/" + scp[2] : raw);
  } catch { return; }
  if (!["https:", "http:", "ssh:", "git:"].includes(url.protocol)) return;
  const host = url.hostname.toLowerCase();
  let path = url.pathname.replace(/\/+$/, "");
  let site: Site;
  if (host === "github.com" || (url.protocol === "ssh:" && host === "ssh.github.com")) {
    site = "github";
  } else {
    let base: URL | undefined;
    try { base = new URL(p.server); } catch { /* 尚未配置 Gitea */ }
    if (url.protocol === "ssh:") {
      if (host !== (p.ssh || "gitea").toLowerCase() && host !== base?.hostname) return;
    } else {
      if (!base || url.host !== base.host) return;
      const prefix = base.pathname.replace(/\/+$/, "");
      if (!path.startsWith(prefix + "/")) return;
      path = path.slice(prefix.length);
    }
    site = "gitea";
  }
  const match = /^\/([\w.-]+)\/([\w.-]+)$/.exec(path);
  if (!match) return;
  const owner = match[1];
  const name = match[2].replace(/\.git$/i, "");
  if (!name) return;
  const server = site === "github" ? "github.com" : p.server.replace(/\/+$/, "");
  const key = JSON.stringify([site, server, p[site], owner, name]);
  return { site, owner, name, key };
}

function readCache(): Map<string, Result> {
  const entries = new Map<string, Result>();
  try {
    const saved = JSON.parse(localStorage.getItem(cacheName) || "[]");
    for (const [key, result] of saved) {
      if (typeof key !== "string" || !Number.isSafeInteger(result?.time) || result.time <= 0) continue;
      if (["private", "public", "internal"].includes(result.value)) {
        entries.set(key, { value: result.value, time: result.time });
      } else if (result.failed) {
        entries.set(key, { error: "上次查询失败，请右键刷新可见性", time: result.time });
      }
    }
  } catch { /* 缓存不可用时仍可从清单恢复 */ }
  return entries;
}

const envs: Env[] = ["windows", "wsl"];

export function useVisibility() {
  const results = reactive(readCache());
  const pending = reactive(new Set<string>());
  const queue = new Map<string, Target>();
  let running = 0;
  let generation = 0;

  const targets = computed(() => {
    const rows = new Map<string, Target[]>();
    const p = store.config?.platforms;
    if (!p) return rows;
    for (const r of allRows.value) {
      const unique = new Map<string, Target>();
      for (const url of [...r.push_urls, r.remote_url]) {
        const t = url && remoteTarget(url, p);
        if (t) unique.set(t.key, t);
      }
      rows.set(rowKey(r), [...unique.values()]);
    }
    return rows;
  });

  function saveLocal() {
    try {
      // 失败只记时间，避免每次启动重试，也不持久化原始错误内容。
      const data = [...results].map(([k, r]) => [k, r.value ? r : { failed: true, time: r.time }]);
      localStorage.setItem(cacheName, JSON.stringify(data));
    } catch { /* 不影响内存中的查询结果 */ }
  }

  function importManifest(env: Env) {
    const config = store.config;
    if (!config) return;
    let changed = false;
    for (const [url, stamp] of Object.entries(store.envs[env].visibility)) {
      const t = remoteTarget(url, config.platforms);
      if (!t || !Number.isSafeInteger(stamp.time) || stamp.time <= 0) continue;
      if (t.site === "gitea" && stamp.server_hash !== config.gitea_site_hash) continue;
      if ((results.get(t.key)?.time ?? 0) >= stamp.time) continue;
      results.set(t.key, { value: stamp.value, time: stamp.time });
      changed = true;
    }
    if (changed) saveLocal();
  }

  // 一批查询结束后按环境合并写入。清单冲突时只保留本地缓存。
  async function exportManifest(env: Env) {
    const config = store.config;
    const state = store.envs[env];
    const snapshot = state.visibility;
    if (!config?.manifest_dir || !state.manifest || !["unchanged", "written"].includes(state.manifest.state)) return;
    const updates: VisibilityMap = {};
    for (const row of state.rows) {
      for (const raw of [...row.push_urls, row.remote_url]) {
        if (!raw) continue;
        const t = remoteTarget(raw, config.platforms);
        if (!t) continue;
        const result = results.get(t.key);
        if (!result?.value) continue;
        let url = raw;
        if (/^https?:\/\//i.test(raw)) {
          const clean = new URL(raw);
          clean.username = clean.password = clean.search = clean.hash = "";
          url = clean.href;
        }
        const server_hash = t.site === "gitea" ? config.gitea_site_hash : undefined;
        const old = snapshot[url];
        if (old && old.time >= result.time && old.server_hash === server_hash) continue;
        updates[url] = { value: result.value, time: result.time, server_hash };
      }
    }
    if (!Object.keys(updates).length) return;
    try {
      const outcome = await api.saveVisibility(env, updates);
      if (state.visibility !== snapshot || config !== store.config) return;
      state.manifest = outcome;
      if (outcome.state === "written" || outcome.state === "unchanged") Object.assign(snapshot, updates);
    } catch (e) {
      if (state.visibility === snapshot && config === store.config)
        state.manifest = { state: "error", message: errText(e) };
    }
  }

  async function query(t: Target, version: number) {
    let result: Result;
    try {
      const value = await api.visibility(t.site, t.owner, t.name);
      result = { value, time: Date.now() };
    } catch (e) {
      result = { error: errText(e), time: Date.now() };
    }
    if (version === generation) {
      results.set(t.key, result);
      pending.delete(t.key);
      saveLocal();
    }
    running--;
    drain();
  }

  function drain() {
    while (queue.size && running < parallelism) {
      const t = queue.values().next().value!;
      queue.delete(t.key);
      running++;
      void query(t, generation);
    }
    if (!running) for (const env of envs) void exportManifest(env);
  }

  function schedule(rows: RepoRow[], force: boolean) {
    for (const row of rows) {
      for (const t of targets.value.get(rowKey(row)) || []) {
        if (pending.has(t.key) || (!force && results.has(t.key))) continue;
        pending.add(t.key);
        queue.set(t.key, t);
      }
    }
    drain();
  }

  watch(() => store.config, () => {
    generation++;
    queue.clear();
    pending.clear();
  }, { flush: "sync" });
  watch(targets, () => {
    for (const env of envs) importManifest(env);
    schedule(allRows.value, false);
  }, { immediate: true });
  onScopeDispose(() => {
    queue.clear();
    generation++;
  });

  function forRow(row: RepoRow, site: Site) {
    return (targets.value.get(rowKey(row)) || []).filter(t => t.site === site).map(t => ({
      full: t.owner + "/" + t.name,
      result: results.get(t.key),
      loading: pending.has(t.key),
    }));
  }

  return {
    forRow,
    refresh: (row?: RepoRow) => schedule(row ? [row] : allRows.value, true),
    hasTargets: (row: RepoRow) => !!targets.value.get(rowKey(row))?.length,
    updating: computed(() => pending.size > 0),
  };
}
