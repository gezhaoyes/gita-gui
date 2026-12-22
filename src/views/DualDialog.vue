<script setup lang="ts">
import { computed, ref, watch } from "vue";
import { NButton, NCheckbox, NInput, NModal, NRadio, NRadioGroup, NSpace, NTag, useDialog } from "naive-ui";
import { api, ENV_LABEL, errText, rowKey, type PushTarget, type RepoRow, type Site } from "../api";
import { loadEnv, store } from "../store";

const props = defineProps<{ show: boolean; rows: RepoRow[] }>();
const emit = defineEmits<{ "update:show": [boolean]; settings: [] }>();
const dialog = useDialog();
const platforms = computed(() => store.config?.platforms);
const labels = { github: "GitHub", gitea: "Gitea" };
const sites: Site[] = ["github", "gitea"];
const create = ref(true);
const sync = ref(true);
const createPrivate = ref(true);
const allowExistingPublic = ref(false);
const busy = ref(false);
const progress = ref("");
const items = ref<Item[]>([]);

function identify(url: string): Site | undefined {
  if (/^https:\/\/[^/]*@/i.test(url) || /[?#]/.test(url)) return;
  const host = /^(?:https:\/\/|git@|ssh:\/\/git@)([^/:@]+)[:/]/i.exec(url)?.[1]?.toLowerCase();
  if (!host) return;
  if (host === "github.com") return "github";
  if (host === (platforms.value?.ssh || "gitea").toLowerCase()) return "gitea";
  try {
    if (host === new URL(platforms.value?.server || "").hostname) return "gitea";
  } catch { /* 站点尚未配置 */ }
}

function makeItem(row: RepoRow) {
  const remote = row.status?.remotes[0];
  const before = { urls: remote?.urls ?? [], push_urls: remote?.push_urls ?? [] };
  const urls = [...new Set([...before.urls, ...before.push_urls])];
  let blocked = "";
  if (!row.status || !row.exists || !row.status.branch) blocked = "请检查路径并切换到本地分支";
  else if (remote && (remote.name !== "origin" || row.status.remotes.length !== 1)) blocked = "仅支持单个 origin 或无远程的仓库";
  else if (urls.some(u => !identify(u)) || new Set(urls.map(identify)).size !== urls.length)
    blocked = "地址无法唯一识别，请检查 Gitea 站点、SSH 别名和远程配置";
  const fetch: Site = identify(remote?.url || "") || "github";
  const name = remote?.url.split(/[/:]/).pop()?.replace(/\.git$/i, "") || row.name;
  const dual = new Set(row.push_urls).size === 2;
  const targets = sites.map(site => ({
    site, name, existing: urls.find(u => identify(u) === site) || null, push: true,
  }));
  return { row, before, targets, fetch, dual, blocked, checked: !blocked && !dual && urls.length === 1,
    done: false, error: "", result: "", undo: false };
}
type Item = ReturnType<typeof makeItem>;
const selected = computed(() => items.value.filter(i => i.checked && !i.done && !i.blocked));
watch(() => props.show, show => {
  if (!show) return;
  items.value = props.rows.map(makeItem);
  create.value = sync.value = true;
  createPrivate.value = true;
  allowExistingPublic.value = false;
  progress.value = "";
});

function address(t: PushTarget) {
  if (t.existing) return t.existing;
  const p = platforms.value;
  if (!p?.[t.site] || (t.site === "gitea" && (!p.server || !p.ssh))) return "";
  return t.site === "github" ? "https://github.com/" + p.github + "/" + t.name + ".git"
    : "git@" + p.ssh + ":" + p.gitea + "/" + t.name + ".git";
}
const issue = computed(() => {
  const seen = new Set<string>();
  for (const i of selected.value) {
    if (!i.targets.some(t => t.push)) return "每个仓库至少选择一个推送目标";
    for (const t of i.targets) {
      if (!t.push && i.fetch !== t.site) continue;
      const url = address(t).toLowerCase();
      if (!url) return "请先在设置中填写平台信息并测试连接";
      if (!t.existing && (!/^[\w][\w.-]{0,99}$/.test(t.name) || /\.git$/i.test(t.name))) return "请填写有效的英文仓库名，不含 .git";
      if (seen.has(url)) return "所选仓库中存在重复目标，请分开处理或修改名称";
      seen.add(url);
    }
  }
  return "";
});

watch(create, enabled => {
  if (!enabled) createPrivate.value = true;
});

function chooseVisibility(value: string | number | boolean) {
  if (busy.value || !create.value) return;
  if (value === "private") {
    createPrivate.value = true;
  } else if (value === "public" && createPrivate.value) {
    dialog.warning({
      title: "确认将新仓库设为公开？",
      content: "本次批量配置中新建的所有仓库都将公开。任何人都可能查看和复制推送的代码及提交历史。即使以后改为私有，也无法收回已复制的内容。",
      positiveText: "确认新建公开仓库",
      negativeText: "保持私有",
      maskClosable: false,
      onPositiveClick: () => {
        if (props.show && create.value && !busy.value) createPrivate.value = false;
      },
    });
  }
}

function chooseExistingPublic(enabled: boolean) {
  if (!enabled) {
    allowExistingPublic.value = false;
    return;
  }
  dialog.warning({
    title: "允许向已有公开仓库推送？",
    content: "任何人都可能查看和复制推送到公开仓库的代码及提交历史。此选项不改变新建仓库的可见性。",
    positiveText: "允许公开推送",
    negativeText: "取消",
    maskClosable: false,
    onPositiveClick: () => {
      if (props.show && !busy.value) allowExistingPublic.value = true;
    },
  });
}

function confirmRun() {
  const count = selected.value.length;
  dialog.warning({
    title: "确认配置 " + count + " 个仓库",
    content: (!create.value ? "不自动建仓。" : createPrivate.value ? "新仓库将设为私有。" : "新仓库将设为公开，任何人都可能看到代码。")
      + (allowExistingPublic.value ? "允许将已有公开仓库添加为推送目标，推送的代码可能公开。" : "不会将已有公开仓库添加为推送目标。")
      + (sync.value ? "将向新增推送地址发送所有本地分支和标签。" : "本次仅配置地址，不会推送代码。")
      + "撤销仅恢复本地地址，无法撤回建仓或推送。",
    positiveText: "开始配置", negativeText: "返回检查", onPositiveClick: () => { void run(); },
  });
}

async function run() {
  busy.value = true;
  const queue = [...selected.value];
  try {
    for (const [index, i] of queue.entries()) {
      progress.value = (index + 1) + " / " + queue.length + " · " + i.row.name;
      i.result = i.error = "";
      try {
        i.result = await api.configurePush({
          env: i.row.env, path: i.row.path, before: i.before, targets: i.targets, fetch: i.fetch,
          create: create.value, create_private: createPrivate.value,
          allow_existing_public: allowExistingPublic.value, sync: sync.value,
        });
        i.undo = i.result !== "配置未变化";
        i.done = true;
        i.checked = false;
      } catch (e) { i.error = errText(e); }
    }
    const failed = queue.filter(i => !i.done).length;
    progress.value = "完成 " + (queue.length - failed) + " 项，失败 " + failed + " 项";
    await Promise.all([...new Set(queue.map(i => i.row.env))].map(loadEnv));
  } finally { busy.value = false; }
}
async function undo(i: Item) {
  busy.value = true;
  try {
    await api.undoPushConfig(i.row.env, i.row.path);
    i.error = "";
    i.undo = i.done = false;
    i.result = "已恢复原地址，远程内容保留";
    await loadEnv(i.row.env);
  } catch (e) { i.error = errText(e); }
  finally { busy.value = false; }
}
</script>

<template>
  <NModal :show="show" preset="card" title="配置双推送" style="width: 880px; max-width: 96vw"
    :closable="!busy" :mask-closable="false" :close-on-esc="!busy" @update:show="v => emit('update:show', v)">
    <NSpace justify="space-between" align="center">
      <span>默认保留拉取来源。已配置双推送的仓库可单独勾选调整。</span>
      <NButton size="small" :disabled="busy" @click="emit('update:show', false); emit('settings')">平台设置</NButton>
    </NSpace>
    <div class="list">
      <section v-for="i in items" :key="rowKey(i.row)">
        <NSpace align="center">
          <NCheckbox v-model:checked="i.checked" :disabled="busy || !!i.blocked || i.done">
            <b :title="i.row.path">{{ i.row.name }}</b> · {{ ENV_LABEL[i.row.env] }}
          </NCheckbox>
          <NTag v-if="i.dual && !i.done" size="small">已有两个推送地址</NTag>
          <span v-if="i.blocked">{{ i.blocked }}</span>
          <NButton v-if="i.undo" size="tiny" :disabled="busy" @click="undo(i)">撤销地址变更</NButton>
        </NSpace>
        <template v-if="!i.blocked">
          <div v-for="t in i.targets" :key="t.site" class="target">
            <b>{{ labels[t.site] }}</b>
            <NRadio :checked="i.fetch === t.site" :disabled="busy || i.done || !i.checked" @change="i.fetch = t.site">拉取</NRadio>
            <NCheckbox v-model:checked="t.push" :disabled="busy || i.done || !i.checked">推送</NCheckbox>
            <span class="address">{{ address(t) || '请先配置平台' }}</span>
            <NInput v-if="!t.existing && (t.push || t.site === i.fetch)" v-model:value="t.name" size="small"
              placeholder="目标仓库名" :disabled="busy || i.done || !i.checked" />
          </div>
          <small v-if="i.checked && !i.targets.find(t => t.site === i.fetch)?.push">注意，推送不包含拉取地址</small>
        </template>
        <div v-if="i.result">{{ i.result }}</div>
        <div v-if="i.error" class="error">{{ i.error }}</div>
      </section>
    </div>
    <NSpace align="center" :size="20">
      <NCheckbox v-model:checked="create" :disabled="busy">自动创建缺失仓库</NCheckbox>
      <NSpace align="center" :size="8">
        <span>新建仓库可见性</span>
        <NRadioGroup :value="createPrivate ? 'private' : 'public'" :disabled="busy || !create" @update:value="chooseVisibility">
          <NRadio value="private">私有</NRadio>
          <NRadio value="public">公开</NRadio>
        </NRadioGroup>
      </NSpace>
    </NSpace>
    <NSpace style="margin-top: 8px" :size="20">
      <NCheckbox :checked="allowExistingPublic" :disabled="busy" @update:checked="chooseExistingPublic">允许向已有公开仓库推送</NCheckbox>
      <NCheckbox v-model:checked="sync" :disabled="busy">向新增推送地址同步所有本地分支和标签</NCheckbox>
    </NSpace>
    <small v-if="create && !createPrivate">新建仓库将公开，请确认所有选中的仓库都可以公开。</small>
    <div v-if="issue && !busy" class="error">{{ issue }}</div>
    <template #footer>
      <NSpace align="center" justify="end">
        <span>{{ progress }}</span>
        <NButton :disabled="busy" @click="emit('update:show', false)">关闭</NButton>
        <NButton type="primary" :disabled="!selected.length || !!issue" :loading="busy" @click="confirmRun">
          {{ selected.some(i => i.error) ? '重试所选' : '配置所选' }} ({{ selected.length }})
        </NButton>
      </NSpace>
    </template>
  </NModal>
</template>

<style scoped>
.list { max-height: 48vh; overflow: auto; margin: 12px 0; }
section { border-top: 1px solid #8884; padding: 12px 4px; }
.target { display: grid; grid-template-columns: 62px 68px 68px minmax(110px, 1fr) minmax(100px, 160px); align-items: center; gap: 6px; margin: 6px 0 0 24px; font-size: 13px; }
.address { overflow-wrap: anywhere; }
.error { color: #d94860; white-space: pre-wrap; overflow-wrap: anywhere; margin-top: 6px; }
small { color: #d58c14; }
</style>
