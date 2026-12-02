<script setup lang="ts">
import { computed, ref, watch } from "vue";
import {
  ArrowDownToLine,
  ArrowLeft,
  ArrowRight,
  ChevronLeft,
  ChevronRight,
  Eye,
  FolderOpen,
  Search,
} from "@lucide/vue";
import { formatNumber, labels, size, t, time } from "./text";
import type { Row, Snapshot, Status } from "./types";
import CompareDialog from "./CompareDialog.vue";

const props = defineProps<{ job: Snapshot; rows: Row[] }>();
defineEmits<{ home: []; export: []; reveal: [] }>();
const query = ref(""),
  filter = ref<Status | null>(null),
  page = ref(0);
const statuses: Status[] = ["compressed", "kept", "skipped"];
const visible = computed(() =>
  props.rows.filter(
    (row) =>
      (!filter.value || row.status === filter.value) &&
      row.file
        .toLocaleLowerCase()
        .includes(query.value.trim().toLocaleLowerCase()),
  ),
);
const pages = computed(() => Math.max(1, Math.ceil(visible.value.length / 40)));
const entries = computed(() =>
  visible.value.slice(page.value * 40, (page.value + 1) * 40),
);
watch([query, filter], () => (page.value = 0));
const percent = computed(() =>
  props.job.processed
    ? Math.round((1000 * props.job.saved) / props.job.processed) / 10
    : 0,
);
const comparable = (row: Row) => row.status === "compressed" && Boolean(row.result);
const canCompare = computed(() => props.rows.some(comparable));
const samples = ref<Row[]>([]);
const isPhoto = (row: Row) => /\.(avif|jxl)$/i.test(row.result ?? "");
function compare(preferred?: Row) {
  const ranked = props.rows.filter(comparable).sort(
    (a, b) => a.after / a.before - b.after / b.before,
  );
  const bestPhotos = ranked.filter(isPhoto);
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
  <section class="intro">
    <h1>
      {{
        job.phase === "finished"
          ? t("整理完成", "Session complete")
          : t("阶段报告", "Session report")
      }}
    </h1>
    <p>
      {{
        job.options?.mode === "archive"
          ? t("原片保险箱", "Original vault")
          : t("日常省空间", "Everyday savings")
      }}
      ·
      {{
        job.options?.output === "mirror"
          ? t("输出至新文件夹", "New folder")
          : t("原地替换", "Replaced in place")
      }}
      · {{ time(job.elapsedMs) }}
    </p>
  </section>
  <section class="result-summary">
    <div>
      <span>{{ t("共节省", "Space saved") }}</span
      ><strong>{{ size(job.saved) }}</strong>
    </div>
    <div class="result-math">
      <b>{{ percent }}%</b
      ><span
        >{{ size(job.processed) }} <ArrowRight :size="13" />
        {{ size(job.processed - job.saved) }}</span
      >
    </div>
  </section>
  <div class="report-actions">
    <button class="primary" @click="$emit('reveal')">
      <FolderOpen :size="16" />{{ t("在 Finder 中打开", "Open in Finder") }}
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
  <h2>
    {{ t("文件明细", "File details") }}
    <small>{{ formatNumber(rows.length) }}</small>
  </h2>
  <div class="filters">
    <button
      v-for="s in statuses"
      :key="s"
      class="filter"
      :aria-pressed="filter === s"
      @click="filter = filter === s ? null : s"
    >
      <i :class="s"></i>{{ labels[s] }} <b>{{ formatNumber(job[s]) }}</b>
    </button>
    <label class="search"
      ><Search :size="14" /><input
        type="search"
        v-model="query"
        :placeholder="t('搜索文件', 'Find a file')"
        :aria-label="t('搜索文件', 'Find a file')"
    /></label>
  </div>
  <div class="details-table">
    <table>
      <thead>
        <tr>
          <th>{{ t("文件", "File") }}</th>
          <th>{{ t("状态", "Status") }}</th>
          <th>{{ t("体积变化", "Size") }}</th>
          <th>{{ t("处理说明", "Details") }}</th>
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
                Math.round(100 * (1 - row.after / row.before))
              }}%)</small
            >
          </td>
          <td>
            {{ labels[row.reason] ?? row.reason }}
            <button v-if="comparable(row)" class="text-button compare-row" @click="compare(row)">
              <Eye :size="14" />{{ t("对比", "Compare") }}
            </button>
          </td>
        </tr>
      </tbody>
    </table>
    <p v-if="!entries.length" class="empty">
      {{ t("没有匹配的文件", "No matching files") }}
    </p>
  </div>
  <div v-if="pages > 1" class="pagination">
    <button
      class="secondary"
      :disabled="page === 0"
      @click="page--"
      :aria-label="t('上一页', 'Previous')"
    >
      <ChevronLeft :size="14" /></button
    >{{ page + 1 }} / {{ pages
    }}<button
      class="secondary"
      :disabled="page + 1 >= pages"
      @click="page++"
      :aria-label="t('下一页', 'Next')"
    >
      <ChevronRight :size="14" />
    </button>
  </div>
  <CompareDialog v-if="samples.length" :samples="samples" @close="samples = []" />
</template>

<style scoped>
.compare-row { display: flex; margin-top: 5px; width: fit-content; padding: 3px 0; font-size: 12px; }
</style>
