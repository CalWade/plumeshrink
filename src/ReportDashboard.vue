<script setup lang="ts">
import { computed, ref } from "vue";
import { ArrowRight, Film, Image as ImageIcon } from "@lucide/vue";
import { bucketLabels, comparable, compareRows, mediaStats, protectionStats, savedBytes, spaceGroups, type Bucket } from "./report";
import { formatNumber, size, t } from "./text";
import type { Row } from "./types";

const props = defineProps<{ rows: Row[]; selected: Bucket | null }>();
const emit = defineEmits<{ select: [bucket: Bucket]; compare: [row: Row] }>();
const groups = computed(() => spaceGroups(props.rows));
const bytes = computed(() => groups.value.reduce(
  (sum, g) => ({ before: sum.before + g.before, after: sum.after + g.after }), { before: 0, after: 0 },
));
const saved = computed(() => bytes.value.before - bytes.value.after);
const metrics = computed(() => (["image", "video"] as const)
  .map(kind => mediaStats(props.rows, kind)).filter(m => m.count > 0));
const hasMediaBytes = computed(() => metrics.value.some(m => m.before > 0));
const protectedGroups = computed(() => protectionStats(props.rows));
const keptCount = computed(() => protectedGroups.value.reduce((sum, g) => sum + g.count, 0));
const leaders = computed(() => props.rows
  .filter(r => r.status === "compressed" && r.mediaKind !== "other" && savedBytes(r) > 0)
  .sort((a, b) => compareRows(a, b, "savings")).slice(0, 5));

const phases = ["before", "after"] as const;
type Phase = typeof phases[number];
const hover = ref<{ key: Bucket; phase: Phase } | null>(null);
const part = (n: number, total: number) => total > 0 ? n / total : 0;
const percent = (ratio: number) => (ratio * 100).toLocaleString(undefined, { maximumFractionDigits: 1 }) + "%";
const width = (n: number) => (part(n, bytes.value.before) * 100) + "%";
const tooltip = computed(() => {
  if (!hover.value) return null;
  const { key, phase } = hover.value;
  const index = groups.value.findIndex(g => g.key === key);
  const group = groups.value[index]!;
  const start = groups.value.slice(0, index).reduce((sum, g) => sum + g[phase], 0);
  return { group, phase, left: width(start + group[phase] / 2) };
});
const mediaLabel = (kind: string) => kind === "image" ? t("图片", "Images") : t("视频", "Videos");
function rateLabel(m: ReturnType<typeof mediaStats>) {
  if (m.speed === null) return t("未记录", "Unrecorded");
  const value = m.speed.toLocaleString(undefined, { maximumFractionDigits: 2 });
  return value + (m.kind === "image" ? t(" 张/秒", " img/s") : " MB/s");
}
function leaderTitle(row: Row) {
  const name = comparable(row) ? t("对比", "Compare") + " · " + row.file : row.file;
  return name + " · " + size(row.before) + " → " + size(row.after) + " (−" + size(savedBytes(row)) + ")";
}
</script>

<template>
  <section class="dashboard" :aria-label="t('数据看板', 'Dashboard')">
    <p v-if="!metrics.length && !keptCount" class="dashboard-empty">
      {{ t("本次没有可统计的媒体文件。", "No media to summarize for this session.") }}
    </p>
    <section v-if="hasMediaBytes" class="space-panel">
      <div class="space-heading">
        <h3>{{ t("空间对比", "Storage comparison") }}</h3>
        <div class="legend" role="group" :aria-label="t('按空间类别筛选明细', 'Filter files by storage category')">
          <button v-for="g in groups" :key="g.key" type="button" :disabled="!g.count"
            :aria-pressed="selected === g.key" @click="emit('select', g.key)">
            <i :data-bucket="g.key"></i>{{ bucketLabels[g.key] }}
          </button>
          <span v-if="saved > 0" class="free-label"><i class="free-key"></i>{{ t("已释放", "Freed") }}</span>
        </div>
      </div>
      <div v-for="phase in phases" :key="phase" class="scale-row">
        <span class="scale-label">{{ phase === "before" ? t("压缩前", "Before") : t("压缩后", "After") }}</span>
        <div class="plot">
          <div class="scale-track">
            <button v-for="g in groups.filter(g => g[phase] > 0)" :key="g.key" type="button"
              class="segment" :data-bucket="g.key" :style="{ width: width(g[phase]) }"
              :aria-label="bucketLabels[g.key] + ' · ' + size(g[phase]) + ' · ' + percent(part(g[phase], bytes[phase]))"
              :aria-pressed="selected === g.key" :aria-describedby="hover?.key === g.key && hover.phase === phase ? 'report-space-tip' : undefined"
              @mouseenter="hover = { key: g.key, phase }" @mouseleave="hover = null"
              @focus="hover = { key: g.key, phase }" @blur="hover = null" @keydown.esc="hover = null"
              @click="hover = null; emit('select', g.key)"></button>
            <span v-if="phase === 'after' && saved > 0" class="freed" :style="{ width: width(saved) }"></span>
          </div>
          <div v-if="tooltip?.phase === phase" id="report-space-tip" role="tooltip" class="space-tip"
            :style="{ left: 'clamp(104px, ' + tooltip.left + ', calc(100% - 104px))' }">
            <strong>{{ bucketLabels[tooltip.group.key] }}</strong> · {{ formatNumber(tooltip.group.count) }} {{ t("个文件", "files") }}
            <div>{{ size(tooltip.group.before) }} → {{ size(tooltip.group.after) }}</div>
            <div>{{ t("占比", "Share") }} {{ percent(part(tooltip.group.before, bytes.before)) }} → {{ percent(part(tooltip.group.after, bytes.after)) }}</div>
          </div>
        </div>
        <b class="scale-total">{{ size(bytes[phase]) }}</b>
      </div>
    </section>

    <div v-if="metrics.length || keptCount" class="dashboard-middle" :class="{ single: !keptCount || !metrics.length }">
      <section v-if="metrics.length" class="panel media-card">
        <table class="media-metrics" :aria-label="t('图片与视频处理统计', 'Image and video statistics')">
          <thead><tr>
            <th scope="col" :title="t('计入已压缩与自动保留的文件', 'Includes compressed and kept files')">{{ t("已处理", "Processed") }}</th>
            <th scope="col">{{ t("体积变化", "Before → after") }}</th>
            <th scope="col" :title="t('逐文件取平均，自动保留计为 0%', 'Mean per-file savings, including kept files at 0%')">{{ t("平均节省", "Mean saved") }}</th>
            <th scope="col" :title="t('按该类文件的处理时长计算，重叠时段只计一次', 'Overlapping processing intervals count once')">{{ t("平均速率", "Throughput") }}</th>
          </tr></thead>
          <tbody><tr v-for="m in metrics" :key="m.kind">
            <th scope="row"><span class="kind"><component :is="m.kind === 'image' ? ImageIcon : Film" :size="13" />
              {{ mediaLabel(m.kind) }} <small>{{ formatNumber(m.count) }}</small></span></th>
            <td><span v-if="m.before" class="media-bytes">{{ size(m.before) }} <ArrowRight :size="10" /><b>{{ size(m.after) }}</b></span><span v-else>—</span></td>
            <td>{{ m.meanSaving === null ? "—" : percent(m.meanSaving) }}</td>
            <td class="media-rate">{{ rateLabel(m) }}</td>
          </tr></tbody>
        </table>
      </section>
      <section v-if="keptCount" class="panel protection-card">
        <header><h3>{{ t("智能保护分布", "Originals kept") }}</h3><small>{{ formatNumber(keptCount) }} {{ t("个原件", "originals") }}</small></header>
        <div class="protection-track" aria-hidden="true">
          <i v-for="g in protectedGroups" :key="g.index" :data-group="g.index" :style="{ width: 100 * g.count / keptCount + '%' }"></i>
        </div>
        <ul class="protection-legend">
          <li v-for="g in protectedGroups" :key="g.index" :title="g.label + ' · ' + formatNumber(g.count) + ' · ' + percent(g.count / keptCount)">
            <i :data-group="g.index"></i><span>{{ g.label }}</span><b>{{ percent(g.count / keptCount) }}</b><small class="sr-only">({{ formatNumber(g.count) }})</small>
          </li>
        </ul>
      </section>
    </div>

    <section v-if="leaders.length" class="top-panel">
      <div class="top-row">
        <h3>{{ t("省空间 Top 5", "Top 5 savers") }}</h3>
        <ol class="leaders">
          <li v-for="row in leaders" :key="row.index">
            <component :is="comparable(row) ? 'button' : 'span'" class="leader" :title="leaderTitle(row)"
              :aria-label="leaderTitle(row)" @click="comparable(row) && emit('compare', row)">
              <span class="leader-name">{{ row.file.split('/').pop() }}</span>
              <b>−{{ size(savedBytes(row)) }}</b>
            </component>
          </li>
        </ol>
      </div>
      <p v-if="saved >= 1_000_000_000" class="equivalent" :title="t('按每张照片 3.2 MB、每部电影 2 GB 估算', 'Based on 3.2 MB per photo and 2 GB per film')">
        {{ t("约可多存", "Room for about") }} {{ formatNumber(Math.floor(saved / 3_200_000)) }} {{ t("张高清照片，或", "HD photos or") }}
        {{ (saved / 2_000_000_000).toLocaleString(undefined, { maximumFractionDigits: 1 }) }} {{ t("部 1080p 电影。", "1080p films.") }}
      </p>
    </section>
  </section>
</template>

<style scoped>
.dashboard { display: grid; gap: 8px; padding: 10px 13px; border-top: 1px solid #d3dfd1; color: var(--ink); font-size: 12px; font-variant-numeric: tabular-nums; }
.dashboard h3 { margin: 0; font-size: 12px; font-weight: 650; }
.dashboard-empty, .equivalent, .scale-label, .protection-card header small { color: var(--muted); }
.space-heading, .legend, .legend button, .free-label, .kind, .media-bytes, .protection-card header, .protection-legend li, .top-row, .leaders, .leader { display: flex; align-items: center; }
.space-heading { gap: 5px 14px; justify-content: space-between; flex-wrap: wrap; margin-bottom: 3px; }
.legend { flex-wrap: wrap; gap: 2px 10px; color: var(--muted); font-size: 11px; }
.legend button, .free-label { gap: 4px; }
.legend button { min-height: 21px; }
.legend button:disabled { opacity: .55; }
.legend button[aria-pressed="true"], .legend button:hover:enabled { color: var(--green); text-decoration: underline; }
.legend i, .protection-legend i { flex: none; width: 8px; height: 8px; border-radius: 2px; }
.scale-row { display: grid; grid-template-columns: 3.7em minmax(0,1fr) 5em; align-items: center; gap: 8px; min-height: 20px; font-size: 11px; }
.scale-total { text-align: right; font-weight: 550; }
.plot { position: relative; min-width: 0; }
.scale-track, .protection-track { display: flex; overflow: hidden; border-radius: 5px; }
.scale-track { height: 13px; background: #ecf0ea; }
.segment, .freed { flex: none; min-width: 0; padding: 0; }
.segment:is(:hover,:focus-visible,[aria-pressed="true"]) { outline: none; box-shadow: inset 0 0 0 2px #1e3d2c80; }
[data-bucket="compressedVideo"] { background: #477568; } [data-bucket="compressedImage"] { background: #a0bd93; }
[data-bucket="keptMedia"] { background: #d6b57a; } [data-bucket="other"] { background: #a9b6b9; }
.freed, .free-key { border: 1px dashed #9bb399; background: #f5f8f2; }
.freed { border-radius: 0 5px 5px 0; }
.space-tip { position: absolute; z-index: 3; bottom: calc(100% + 3px); transform: translateX(-50%); width: max-content; max-width: 208px; pointer-events: none; color: white; background: #263d30; box-shadow: 0 3px 12px #1d352329; padding: 6px 9px; border-radius: 7px; }
.dashboard-middle { display: grid; grid-template-columns: minmax(0,1.28fr) minmax(0,1fr); gap: 8px; }
.dashboard-middle.single { grid-template-columns: minmax(0,1fr); }
.panel { min-width: 0; padding: 8px 10px; background: #fff; border: 1px solid var(--line); border-radius: 9px; }
.media-metrics { font-size: 11px; white-space: nowrap; }
.media-metrics :is(th,td) { padding: 3px 0 3px 6px; text-align: right; background: none; border: 0; }
.media-metrics :is(th,td):first-child { padding-left: 0; text-align: left; }
.media-metrics thead th { font-weight: 500; color: var(--muted); }
.media-metrics tbody tr:first-child :is(th,td) { border-top: 1px solid #ebefe8; }
.media-metrics tbody th { color: var(--ink); font-weight: 550; }
.kind, .media-bytes, .protection-legend li { gap: 4px; }
.kind svg { color: var(--green); }
.kind small { color: var(--muted); font-weight: 450; font-size: 10px; }
.media-bytes { justify-content: flex-end; color: var(--muted); }
.media-bytes b { color: var(--ink); font-weight: 550; }
.protection-card header { justify-content: space-between; gap: 5px; }
.protection-card header small { font-size: 10px; }
.protection-track { height: 6px; margin: 6px 0; }
.protection-legend { display: flex; flex-wrap: wrap; gap: 3px 10px; font-size: 10.5px; line-height: 1.4; color: var(--muted); }
.protection-legend li { max-width: 100%; }
.protection-legend b { font-weight: 550; color: var(--ink); }
[data-group="0"] { background: #63846c; } [data-group="1"] { background: #a0b992; }
[data-group="2"] { background: #e1c996; } [data-group="3"] { background: #bd996b; }
[data-group="4"] { background: #8198a3; } [data-group="5"] { background: #b4acc1; }
.top-panel { min-width: 0; border-top: 1px solid var(--line); padding-top: 6px; }
.top-row { gap: 10px; }
.top-row h3 { flex: none; }
.leaders { flex: 1; min-width: 0; gap: 5px; overflow-x: auto; padding: 2px; }
.leaders li { flex: 0 1 auto; min-width: 86px; max-width: 180px; }
.leader { gap: 5px; min-height: 24px; max-width: 100%; padding: 2px 7px; border: 1px solid #d8e3d5; border-radius: 14px; background: #fff; font-size: 11px; }
button.leader:hover { background: #e9f1e6; border-color: #b0c5af; }
button.leader:focus-visible { outline-offset: -2px; }
.leader-name { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
.leader b { flex: none; color: var(--green); font-size: 10px; font-weight: 600; }
.equivalent { margin-top: 2px; font-size: 11px; }
@media (max-width: 730px) {
  .dashboard { padding: 8px 10px; gap: 6px; }
  .panel { padding: 6px 8px; }
  .legend { column-gap: 7px; }
  .leaders li { flex: none; max-width: 145px; }
}
@media (max-width: 560px) {
  .dashboard-middle { grid-template-columns: minmax(0,1fr); }
}
</style>
