<script setup lang="ts">
import { computed, nextTick, ref, watch } from "vue";
import {
  ArrowDownToLine,
  ArrowLeft,
  ArrowRight,
  ChartNoAxesColumn,
  ChevronDown,
  Eye,
  FolderOpen,
  FolderSearch,
  Search,
  X,
} from "@lucide/vue";
import { formatNumber, labels, size, t, time } from "./text";
import type { Row, Snapshot, Status, VideoDiagnostics } from "./types";
import CompareDialog from "./CompareDialog.vue";
import ReportDashboard from "./ReportDashboard.vue";
import ReportSortMenu from "./ReportSortMenu.vue";
import { bucketLabels, bucketOf, comparable, compareRows, countReasons, reasonName, savingRatio, type Bucket, type Sort } from "./report";

const props = defineProps<{ job: Snapshot; rows: Row[] }>();
defineEmits<{ home: []; export: []; reveal: [index?: number] }>();
const expanded = ref(false);
const query = ref("");
const sort = ref<Sort>("scan");
const status = ref<Status | null>(null);
const reason = ref<string | null>(null);
const category = ref<Bucket | null>(null);
const statuses = [null, "compressed", "kept", "skipped"] as const;
const counts = computed(() => {
  const n = { compressed: 0, kept: 0, skipped: 0 };
  for (const row of props.rows) n[row.status]++;
  return n;
});
const scoped = computed(() => props.rows.filter(r =>
  (!status.value || r.status === status.value) &&
  (!category.value || bucketOf(r) === category.value),
));
const reasons = computed(() => status.value === "kept" || status.value === "skipped" ? countReasons(scoped.value) : []);
const visible = computed(() => {
  const keyword = query.value.trim().normalize().toLocaleLowerCase();
  const matches = scoped.value.filter(row => {
    if (reason.value && row.reason !== reason.value) return false;
    return !keyword || row.file.normalize().toLocaleLowerCase().includes(keyword) ||
      row.result?.normalize().toLocaleLowerCase().includes(keyword);
  });
  return matches.sort((a, b) => compareRows(a, b, sort.value));
});

const list = ref<HTMLElement>(), viewport = ref<HTMLElement>();
const limit = ref(80);
const entries = computed(() => visible.value.length > 100 ? visible.value.slice(0, limit.value) : visible.value);
const more = computed(() => entries.value.length < visible.value.length);
function append() { limit.value = Math.min(visible.value.length, limit.value + 80); }
function onScroll() {
  const el = viewport.value;
  if (more.value && el && el.scrollHeight - el.scrollTop - el.clientHeight < 240) append();
}
watch([query, status, reason, category, sort, () => props.rows], () => {
  limit.value = 80;
  if (viewport.value) viewport.value.scrollTop = 0;
});
function selectStatus(value: Status | null) {
  status.value = value;
  reason.value = null;
  category.value = null;
}
async function selectCategory(value: Bucket) {
  const matchingStatuses = new Set(props.rows.filter(row => bucketOf(row) === value).map(row => row.status));
  const [onlyStatus] = matchingStatuses;
  selectStatus(matchingStatuses.size === 1 ? onlyStatus : null);
  category.value = value;
  query.value = "";
  await nextTick();
  if (viewport.value) viewport.value.scrollTop = 0;
  list.value?.focus({ preventScroll: true });
  list.value?.querySelector(".file-toolbar")?.scrollIntoView({ block: "nearest" });
}
const percent = computed(() =>
  props.job.processed
    ? Math.round((1000 * props.job.saved) / props.job.processed) / 10
    : 0,
);
const stages: Record<VideoDiagnostics["stage"], string> = {
  probe: t("源文件探测", "Source inspection"),
  fileAccess: t("文件访问", "File access"),
  publication: t("保存结果", "Publishing output"),
  admission: t("编码前检查", "Admission"),
  sampling: t("片段试压", "Trial encoding"),
  encoding: t("编码与封装", "Encoding and muxing"),
  metadata: t("继承文件信息", "Metadata transfer"),
  verification: t("输出校验", "Output verification"),
  sizeGuard: t("体积核对", "Size check"),
  complete: t("完成", "Complete"),
};
const seconds = (n: number) => n.toLocaleString(undefined, { maximumFractionDigits: 6 }) + " s";
const canCompare = computed(() => props.rows.some(comparable));
const samples = ref<Row[]>([]);
function compare(preferred?: Row) {
  const ranked = props.rows.filter(comparable).sort((a, b) => compareRows(a, b, "ratio"));
  const bestPhotos = ranked.filter(r => r.mediaKind === "image");
  const pool = (bestPhotos.length ? bestPhotos : ranked).slice(0, 10);
  const selected = preferred ? [preferred] : [];
  const candidates = pool.filter((row) => row.index !== preferred?.index);
  while (selected.length < (preferred ? 5 : 4) && candidates.length) {
    const i = Math.floor(Math.random() * candidates.length);
    selected.push(candidates.splice(i, 1)[0]!);
  }
  samples.value = selected;
}
</script>
<template>
  <section class="intro report-intro">
    <h1>{{ job.phase === "finished" ? t("整理完成", "Session complete") : t("阶段报告", "Session report") }}</h1>
    <p>
      {{ job.options?.mode === "archive" ? t("原片保险箱", "Original vault") : t("日常省空间", "Everyday savings") }}
      · {{ job.options?.output === "mirror" ? t("输出至新文件夹", "New folder") : t("原地替换", "Replaced in place") }}
      · {{ time(job.elapsedMs) }}
    </p>
  </section>
  <div class="report-body">
    <section class="report-overview" :class="{ expanded }">
      <div class="result-summary">
        <div class="saving-amount"><span>{{ t("共节省", "Space saved") }}</span><strong>{{ size(job.saved) }}</strong></div>
        <div v-if="job.processed > 0" class="result-math">
          <b>{{ percent }}%</b><span>{{ size(job.processed) }} <ArrowRight :size="11" /> {{ size(job.processed - job.saved) }}</span>
        </div>
        <button class="dashboard-toggle" type="button" :aria-expanded="expanded" aria-controls="report-dashboard" @click="expanded = !expanded">
          <ChartNoAxesColumn :size="14" />{{ expanded ? t("收起看板", "Hide dashboard") : t("展开数据看板", "Show dashboard") }}
          <ChevronDown :size="12" :class="{ rotated: expanded }" />
        </button>
      </div>
      <div id="report-dashboard">
        <ReportDashboard v-if="expanded" :rows="rows" :selected="category" @select="selectCategory" @compare="compare" />
      </div>
    </section>
    <div class="report-actions">
      <button class="primary" @click="$emit('reveal')">
        <FolderOpen :size="16" />{{ t("在 Finder 中显示", "Show in Finder") }}
      </button>
      <button class="secondary" @click="$emit('export')">
        <ArrowDownToLine :size="16" />{{ t("导出明细 CSV", "Export CSV") }}
      </button>
      <button v-if="canCompare" class="secondary" @click="compare()">
        <Eye :size="16" />{{ t("画质抽检", "Review quality") }}
      </button>
      <button class="text-button" @click="$emit('home')">
        <ArrowLeft :size="14" />{{ t("继续整理", "Start another") }}
      </button>
    </div>
    <section ref="list" class="report-files" tabindex="-1" aria-labelledby="file-details-title">
      <div class="file-toolbar">
        <h2 id="file-details-title">
          {{ t("文件明细", "File details") }}
          <small v-if="visible.length !== rows.length" aria-live="polite">{{ formatNumber(visible.length) }} / {{ formatNumber(rows.length) }}</small>
        </h2>
        <div class="segments" role="group" :aria-label="t('按状态筛选', 'Filter by status')">
          <button
            v-for="s in statuses"
            :key="s ?? 'all'"
            class="filter"
            :aria-pressed="status === s"
            @click="selectStatus(s)"
          >
            <i v-if="s" :class="s"></i>{{ s ? labels[s] : t("全部", "All") }} <b>{{ formatNumber(s ? counts[s] : rows.length) }}</b>
          </button>
        </div>
        <div class="toolbar-tools">
          <div class="file-search">
            <button v-if="category" class="category-tag" type="button"
              :title="bucketLabels[category] + ' · ' + t('清除类别筛选', 'Clear category filter')"
              :aria-label="t('清除类别筛选', 'Clear category filter') + ' · ' + bucketLabels[category]" @click="selectStatus(null)">
              <X :size="12" />
            </button>
            <Search v-else :size="13" aria-hidden="true" />
            <input type="search" v-model="query" :placeholder="category ? bucketLabels[category] : t('搜索文件', 'Search')"
              :aria-label="category ? t('在此类别中搜索', 'Search in') + ' · ' + bucketLabels[category] : t('搜索文件', 'Find a file')" />
          </div>
          <ReportSortMenu v-model="sort" />
        </div>
      </div>
      <div v-if="reasons.length" class="reason-filters" role="group" :aria-label="t('按原因筛选', 'Filter by reason')">
        <button v-for="[key, count] in reasons" :key="key" class="reason-tag" :aria-pressed="reason === key"
          @click="reason = reason === key ? null : key">{{ reasonName(key) }} <b>{{ formatNumber(count) }}</b></button>
      </div>
      <div class="details-table file-viewport" ref="viewport" @scroll.passive="onScroll" tabindex="0" role="region" aria-labelledby="file-details-title">
        <table>
          <thead>
            <tr>
              <th>{{ t("文件", "File") }}</th>
              <th>{{ t("状态", "Status") }}</th>
              <th>{{ t("体积变化", "Size") }}</th>
              <th>{{ t("处理说明", "Details") }}</th>
              <th class="action-head">{{ t("操作", "Actions") }}</th>
            </tr>
          </thead>
          <tbody>
            <tr v-for="row in entries" :key="row.index">
              <td class="file-path">
                {{ row.file
                }}<small v-if="row.result && row.result !== row.file"
                  >→ {{ row.result }}</small
                >
              </td>
              <td>
                <span class="status"
                  ><i :class="row.status"></i>{{ labels[row.status] }}</span
                >
              </td>
              <td class="file-size">
                {{ size(row.before)
                }}<small v-if="row.status === 'compressed'"
                  >→ {{ size(row.after) }} (−{{
                    Math.round(100 * savingRatio(row))
                  }}%)</small
                >
              </td>
              <td>
                {{ labels[row.reason] ?? row.reason }}
                <details v-if="row.diagnostics" class="diagnostics">
                  <summary>{{ t("技术诊断", "Technical diagnostics") }}</summary>
                  <dl>
                    <dt>{{ t("处理阶段", "Stage") }}</dt><dd>{{ stages[row.diagnostics.stage] }}</dd>
                    <dt>{{ t("编码档位", "Encoding profile") }}</dt><dd>{{ row.diagnostics.profile }}</dd>
                    <template v-if="row.diagnostics.track">
                      <dt>{{ t("相关轨道", "Track") }}</dt><dd>{{ row.diagnostics.track }}</dd>
                    </template>
                    <template v-if="row.diagnostics.candidateBytes != null">
                      <dt>{{ t("候选体积", "Candidate size") }}</dt><dd>{{ formatNumber(row.diagnostics.candidateBytes) }} B</dd>
                    </template>
                    <template v-if="row.diagnostics.sampleGainPercent != null">
                      <dt>{{ t("三段试压节省", "Trial savings") }}</dt><dd>{{ row.diagnostics.sampleGainPercent.toFixed(2) }}%</dd>
                    </template>
                    <template v-if="row.diagnostics.sampleError">
                      <dt>{{ t("试压未完成，已转全片编码", "Trial failed, continued with full encode") }}</dt>
                      <dd>{{ row.diagnostics.sampleError }}</dd>
                    </template>
                    <template v-if="row.diagnostics.durationAdjustment">
                      <dt>{{ t("时长修正", "Duration correction") }}</dt>
                      <dd>{{ t("容器", "Header") }} {{ row.diagnostics.durationAdjustment.containerSeconds == null ? "—" : seconds(row.diagnostics.durationAdjustment.containerSeconds) }} ·
                        {{ t("画面包", "Video packets") }} {{ seconds(row.diagnostics.durationAdjustment.videoPacketSeconds) }} ·
                        {{ t("采用", "Used") }} {{ seconds(row.diagnostics.durationAdjustment.effectiveSeconds) }}</dd>
                    </template>
                    <template v-if="row.diagnostics.audioCopyRetries.length">
                      <dt>{{ t("改为复制音轨", "Audio copy retry") }}</dt><dd>{{ row.diagnostics.audioCopyRetries.map(i => "a:" + i).join(", ") }}</dd>
                    </template>
                    <template v-if="row.diagnostics.detail">
                      <dt>{{ t("详细原因", "Detail") }}</dt><dd>{{ row.diagnostics.detail }}</dd>
                    </template>
                  </dl>
                </details>
              </td>
              <td><div class="row-actions">
                <button v-if="comparable(row)" class="row-action" :title="t('对比', 'Compare') + ' · ' + row.file"
                  :aria-label="t('对比', 'Compare') + ' · ' + row.file" @click="compare(row)">
                  <Eye :size="15" /><span>{{ t("对比", "Compare") }}</span>
                </button>
                <button class="row-action reveal-file" :title="t('在访达中显示', 'Reveal in Finder') + ' · ' + (row.result || row.file)"
                  :aria-label="t('在访达中显示', 'Reveal in Finder') + ' · ' + row.file" @click="$emit('reveal', row.index)"><FolderSearch :size="15" /></button>
              </div></td>
            </tr>
          </tbody>
        </table>
        <p v-if="!entries.length" class="empty">
          {{ t("没有匹配的文件", "No matching files") }}
        </p>
        <button v-if="more" class="load-more" @click="append">{{ t("显示更多", "Show more") }} · {{ formatNumber(entries.length) }} / {{ formatNumber(visible.length) }}</button>
      </div>
    </section>
  </div>
  <CompareDialog v-if="samples.length" :samples="samples" @close="samples = []" />
</template>

<style scoped>
.report-intro { flex: none; margin: 0 0 12px; }
.report-intro h1 { font-size: clamp(27px, 3.4vw, 34px); }
.report-intro p { margin-top: 3px; font-size: 12px; }
.report-body { display: flex; flex: 1; flex-direction: column; min-height: 0; overflow: auto; overflow-anchor: none; }
.report-overview { flex: none; border: 1px solid #c9d8c8; border-radius: 14px; background: #f5f7f1; }
.result-summary { display: flex; align-items: center; gap: 15px; padding: 12px 16px; border-radius: 13px; background: linear-gradient(108deg, #eaf2e4, #e3eee5); }
.expanded .result-summary { border-radius: 13px 13px 0 0; }
.saving-amount, .result-math { display: grid; gap: 2px; font-variant-numeric: tabular-nums; }
.saving-amount span, .result-math span { font-size: 12px; color: var(--muted); }
.saving-amount strong { color: var(--green); font-size: 33px; font-weight: 650; letter-spacing: -.055em; line-height: 1.05; }
.result-math { padding-left: 15px; border-left: 1px solid #cadbc9; }
.result-math b { font-size: 17px; font-weight: 620; line-height: 1.2; color: var(--green); }
.result-math span, .dashboard-toggle, .report-actions, .toolbar-tools, .file-toolbar, .file-search,
.segments, .filter, .reason-filters, .row-actions, .row-action, .category-tag { display: flex; align-items: center; }
.result-math span { gap: 4px; }
.dashboard-toggle { gap: 5px; margin-left: auto; padding: 5px 8px; border: 1px solid #bccfbd; border-radius: 8px; color: var(--green); background: #f6faf3; font-size: 12px; font-weight: 550; white-space: nowrap; }
.dashboard-toggle:hover, .dashboard-toggle[aria-expanded="true"] { background: #dceadb; }
.dashboard-toggle:focus-visible, .category-tag:focus-visible { outline: none; box-shadow: 0 0 0 2px #517c6266; }
.rotated { transform: rotate(180deg); }
.report-actions { flex: none; gap: 7px; margin: 10px 0 15px; }
.report-actions :is(.primary,.secondary) { min-height: 31px; padding: 5px 10px; font-size: 12px; }
.report-actions .text-button { font-size: 12px; }
.report-files { display: flex; flex: 1 1 0; flex-direction: column; min-height: 0; }
.report-files:focus { outline: none; }
.file-toolbar { flex: none; gap: clamp(7px, 1vw, 12px); margin-bottom: 8px; }
.file-toolbar h2 { flex: none; white-space: nowrap; }
.file-toolbar h2 small { font-size: 11px; font-variant-numeric: tabular-nums; }
.toolbar-tools { flex: 0 1 auto; min-width: 0; gap: 6px; margin-left: auto; }
.file-search { flex: 0 1 auto; width: clamp(80px, 12vw, 132px); min-width: 58px; height: 29px; gap: 4px; padding: 0 7px; border: 1px solid var(--line); border-radius: 8px; background: #fff; color: var(--muted); }
.file-search svg { flex: none; }
.file-search input { width: 100%; min-width: 0; outline: none; background: transparent; font-size: 12px; color: var(--ink); }
.file-search:focus-within { border-color: #7b9e83; box-shadow: 0 0 0 1px #7b9e8333; }
.category-tag { justify-content: center; flex: none; width: 18px; height: 18px; border-radius: 5px; background: #e3eddf; color: var(--green); }
.segments { min-width: 0; gap: 1px; overflow-x: auto; scrollbar-width: none; padding: 2px; background: #edf0e9; border-radius: 16px; }
.segments::-webkit-scrollbar { display: none; }
.segments .filter { flex: none; gap: 4px; padding: 3px 7px; border: 1px solid transparent; border-radius: 13px; font-size: 12px; font-weight: 550; color: var(--muted); white-space: nowrap; }
.filter b { font-weight: 600; font-variant-numeric: tabular-nums; }
.filter:focus-visible { outline-offset: -2px; }
.segments .filter[aria-pressed="true"] { background: #fff; border-color: var(--line); color: var(--ink); box-shadow: 0 1px 2px #21382512; }
.reason-filters { flex: none; gap: 4px; flex-wrap: wrap; margin-bottom: 7px; }
.reason-tag { color: var(--muted); font-size: 11px; border-radius: 11px; padding: 2px 7px; border: 1px solid var(--line); background: #fff; }
.reason-tag b { font-weight: 550; margin-left: 2px; }
.reason-tag[aria-pressed="true"] { color: var(--green); background: #e7efe3; border-color: #a6bea5; }
.file-viewport { flex: 0 1 auto; min-height: 76px; overflow-anchor: none; }
.file-viewport table { table-layout: fixed; }
.file-viewport th { position: sticky; top: 0; z-index: 1; }
.file-viewport th:first-child { width: 26%; } .file-viewport th:nth-child(2) { width: 12%; }
.file-viewport th:nth-child(3) { width: 18%; } .file-viewport th:last-child { width: 90px; }
.file-viewport td { overflow-wrap: anywhere; }
.file-viewport td, .file-viewport th { padding: 9px 8px; }
.file-viewport td:first-child, .file-viewport th:first-child { padding-left: 12px; }
.file-viewport .file-size { white-space: normal; }
.action-head { text-align: right; }
.row-actions { gap: 2px; justify-content: flex-end; }
.row-action { gap: 3px; justify-content: center; min-width: 25px; min-height: 28px; border-radius: 5px; color: var(--green); font-size: 11px; }
.row-action:hover { background: var(--pale); }
.load-more { display: block; width: 100%; border-top: 1px solid var(--line); padding: 9px; font-size: 12px; color: var(--green); }
@media (max-width: 730px) {
  .file-toolbar { gap: 6px; }
  .file-toolbar h2 small { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); }
  .segments .filter { padding-inline: 5px; gap: 3px; }
}
@media (max-width: 780px) {
  .row-action span { display: none; }
  .file-viewport th:last-child { width: 62px; }
  .file-viewport th:nth-child(2) { width: 84px; }
  .file-viewport .status { white-space: normal; }
}
.diagnostics { clear: both; margin-top: 6px; font-size: 12px; }
.diagnostics summary { cursor: pointer; width: fit-content; color: var(--muted); }
.diagnostics dl { display: grid; grid-template-columns: auto minmax(0, 1fr); gap: 4px 10px; margin: 8px 0; }
.diagnostics dd { margin: 0; overflow-wrap: anywhere; font-variant-numeric: tabular-nums; }
</style>
