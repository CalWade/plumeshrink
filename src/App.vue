<script setup lang="ts">
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import {
  ArrowDownToLine,
  ArrowRight,
  Check,
  ChevronDown,
  CirclePause,
  Feather,
  FolderOpen,
  FolderUp,
  HardDrive,
  Image as ImageIcon,
  LoaderCircle,
  LockKeyhole,
  Pause,
  Play,
  ShieldCheck,
  SlidersHorizontal,
  X,
} from "@lucide/vue";
import { useCompression } from "./useCompression";
import { formatNumber, message, size, t, time, zh } from "./text";
import ReportView from "./ReportView.vue";
import "./style.css";

const {
  view,
  options,
  folder,
  job,
  rows,
  busy,
  scanning,
  drag,
  error,
  notice,
  modal,
  advanced,
  canStart,
  choose,
  updateOutput,
  start,
  action,
  exportReport,
  reveal,
  home,
} = useCompression();
const stopped = computed(() =>
  ["paused", "interrupted", "lowDisk"].includes(job.value?.phase ?? ""),
);
const phaseName = computed(
  () =>
    ({
      running: t("正在压缩", "Compressing"),
      pausing: t("正在完成当前文件", "Finishing current files"),
      paused: t("队列已暂停", "Queue paused"),
      interrupted: t("发现未完成的任务", "Unfinished session"),
      lowDisk: t("磁盘空间不足，已安全暂停", "Paused to protect disk space"),
      cancelling: t("正在结束任务", "Finishing the session"),
      stopping: t("正在保存进度", "Saving progress"),
    })[job.value?.phase ?? ""] ?? t("正在准备", "Preparing"),
);
const filePhases = {
  preparing: t("准备中", "Preparing"),
  sampling: t("片段试压", "Testing clips"),
  encoding: t("编码中", "Encoding"),
  checking: t("校验和写入", "Verifying and saving"),
};
const dialog = ref<HTMLDialogElement>();
watch(modal, async (v) => {
  await nextTick();
  if (v && !dialog.value?.open) dialog.value?.showModal();
  else if (!v && dialog.value?.open) dialog.value.close();
});
const undoDrop = (event: DragEvent) => event.preventDefault();
onMounted(() => {
  document.documentElement.lang = zh ? "zh-CN" : "en";
  window.addEventListener("dragover", undoDrop);
  window.addEventListener("drop", undoDrop);
});
onUnmounted(() => {
  window.removeEventListener("dragover", undoDrop);
  window.removeEventListener("drop", undoDrop);
});
</script>

<template>
  <div class="shell" :class="{ 'report-shell': view === 'report' }">
    <header class="appbar">
      <div class="wordmark">
        <span class="brand-icon"><Feather :size="21" /></span
        ><span v-if="zh">轻羽</span><i>Plume</i>
      </div>
      <span class="local"
        ><LockKeyhole :size="13" />{{ t("本机处理", "On this Mac") }}</span
      >
    </header>
    <main>
      <template v-if="view === 'home'">
        <section class="intro">
          <h1>{{ t("为媒体文件瘦身", "Compress your media") }}</h1>
          <p>
            {{
              t(
                "选好用途，放入文件夹。轻羽会为每个文件选择合适的处理方式。",
                "Choose a mode and a folder. Plume finds the right treatment for each file.",
              )
            }}
          </p>
        </section>
        <fieldset class="modes">
          <legend>{{ t("压缩模式", "Compression mode") }}</legend>
          <div class="mode-grid">
            <label
              class="mode-card"
              :class="{ chosen: options.mode === 'archive' }"
            >
              <input
                type="radio"
                value="archive"
                v-model="options.mode"
                name="mode"
              />
              <span class="card-top"
                ><span class="card-icon archive-icon"
                  ><ShieldCheck :size="21" /></span
                ><span class="radio-dot"><Check :size="11" /></span
              ></span>
              <strong>{{ t("原片保险箱", "Original vault") }}</strong>
              <span>{{
                t(
                  "保留每一处细节，适合原片、截图和日后精修。",
                  "Retain every detail for originals, screenshots and future edits.",
                )
              }}</span>
              <small>{{
                t(
                  "原始画质保留 · 通常节省 20%～40%",
                  "Original quality · typically 20–40% smaller",
                )
              }}</small>
            </label>
            <label
              class="mode-card"
              :class="{ chosen: options.mode === 'everyday' }"
            >
              <input
                type="radio"
                value="everyday"
                v-model="options.mode"
                name="mode"
              />
              <span class="card-top"
                ><span class="card-icon"><Feather :size="21" /></span
                ><span class="radio-dot"><Check :size="11" /></span
              ></span>
              <strong>{{ t("日常省空间", "Everyday savings") }}</strong>
              <span>{{
                t(
                  "保留自然观感，适合旅行照片和剪好的视频。",
                  "Keep photos and finished videos looking natural in less space.",
                )
              }}</span>
              <small>{{
                t(
                  "肉眼无感瘦身 · 通常节省 60%～85%",
                  "Visually lossless · typically 60–85% smaller",
                )
              }}</small>
            </label>
          </div>
        </fieldset>
        <section class="advanced">
          <button
            class="advanced-toggle"
            :aria-expanded="advanced"
            @click="advanced = !advanced"
          >
            <SlidersHorizontal :size="16" /><b>{{
              t("高级选项", "Advanced options")
            }}</b>
            <span class="summary"
              >{{
                options.output === "mirror"
                  ? t("输出至新文件夹", "New folder")
                  : t("原地替换", "Replace in place")
              }}<template v-if="options.mode === 'everyday'">
                ·
                {{
                  options.speed === "compact"
                    ? t("极限省空间", "Smallest size")
                    : t("极速省电", "Fast encoding")
                }}</template
              ></span
            >
            <ChevronDown :class="{ turned: advanced }" :size="16" />
          </button>
          <div v-if="advanced" class="advanced-body">
            <label
              ><b>{{ t("输出位置", "Output location") }}</b>
              <select
                :value="options.output"
                @change="
                  updateOutput(
                    ($event.target as HTMLSelectElement).value as
                      | 'mirror'
                      | 'inPlace',
                  )
                "
              >
                <option value="mirror">
                  {{ t("在原目录旁创建新文件夹", "Create a sibling folder") }}
                </option>
                <option value="inPlace">
                  {{
                    t(
                      "原地替换，原件移入废纸篓",
                      "Replace in place and trash originals",
                    )
                  }}
                </option>
              </select>
            </label>
            <label v-if="options.mode === 'everyday'"
              ><b>{{ t("压缩倾向", "Compression preference") }}</b>
              <select v-model="options.speed">
                <option value="compact">
                  {{
                    t(
                      "极限省空间，精细编码",
                      "Maximum compression · takes longer",
                    )
                  }}
                </option>
                <option value="fast">
                  {{
                    t(
                      "极速省电，优先处理速度",
                      "Fast and efficient · prioritizes speed",
                    )
                  }}
                </option>
              </select>
            </label>
          </div>
        </section>
        <button
          class="dropbox"
          :class="{ hover: drag, selected: folder }"
          @click="choose"
          :disabled="busy"
          :aria-busy="scanning"
        >
          <span class="folder-icon"
            ><LoaderCircle v-if="scanning" class="spin" /><FolderOpen
              v-else-if="folder" /><FolderUp v-else
          /></span>
          <span class="drop-copy">
            <strong>{{
              scanning
                ? t("正在扫描文件夹…", "Scanning folder…")
                : folder
                  ? folder.root.split("/").pop()
                  : t("将文件夹拖到这里", "Drop a folder here")
            }}</strong>
            <span v-if="folder"
              >{{ formatNumber(folder.images) }} {{ t("张图片", "images") }} ·
              {{ formatNumber(folder.videos) }} {{ t("个视频", "videos") }} ·
              {{ size(folder.bytes) }}</span
            >
            <span v-else>{{
              t(
                "支持包含子文件夹的照片和视频目录",
                "Photos, videos and nested folders are supported",
              )
            }}</span>
          </span>
          <span class="secondary pick">{{
            folder
              ? t("重新选择", "Choose another")
              : t("选择文件夹", "Choose folder")
          }}</span>
        </button>
        <div class="bottom-actions">
          <span
            ><ShieldCheck :size="15" />{{
              options.output === "mirror"
                ? t("原文件保留在原目录", "Originals stay in their folder")
                : t(
                    "校验成功后将原件移入废纸篓",
                    "Verified originals move to Trash",
                  )
            }}</span
          >
          <button class="primary" :disabled="!canStart" @click="start()">
            {{ t("开始智能压缩", "Start compression")
            }}<ArrowRight :size="17" />
          </button>
        </div>
      </template>
      <template v-if="view === 'progress' && job">
        <section class="intro">
          <h1>{{ phaseName }}</h1>
          <p class="path">{{ job.root }}</p>
        </section>
        <section class="progress-panel">
          <div class="progress-head">
            <span class="card-icon"
              ><CirclePause v-if="stopped" /><Feather v-else /></span
            ><strong
              >{{ Math.floor(job.fraction * 100) }}<small>%</small></strong
            >
          </div>
          <progress
            :value="job.fraction"
            max="1"
            :aria-label="t('总体进度', 'Overall progress')"
          ></progress>
          <div class="stats-line">
            <span
              >{{ formatNumber(job.completed) }} / {{ formatNumber(job.total) }}
              {{ t("个文件", "files") }}</span
            ><span>{{ time(job.elapsedMs) }}</span>
          </div>
          <div class="savings">
            <ArrowDownToLine :size="18" />{{ t("已节省", "Space saved") }}
            <b>{{ size(job.saved) }}</b>
          </div>
        </section>
        <section
          v-if="
            job.phase === 'lowDisk' ||
            job.phase === 'interrupted' ||
            job.phase === 'paused'
          "
          class="callout"
          role="status"
        >
          <HardDrive :size="20" />
          <div>
            <strong>{{ phaseName }}</strong>
            <p v-if="job.phase === 'lowDisk'">
              {{
                t(
                  "请清理磁盘空间或清空废纸篓，然后继续压缩。",
                  "Free disk space or empty Trash, then resume.",
                )
              }}
              <span v-if="job.free != null"
                >{{ t("当前剩余", "Available") }} {{ size(job.free) }}。</span
              >
            </p>
            <p v-else-if="job.message">{{ message(job.message) }}</p>
            <p>
              {{ t("已完成", "Completed") }} {{ formatNumber(job.completed) }} ·
              {{ t("剩余", "Remaining") }}
              {{ formatNumber(job.total - job.completed) }}
            </p>
          </div>
        </section>
        <ul v-else-if="job.current.length" class="file-list">
          <li v-for="file in job.current" :key="file.path">
            <div class="file-progress-head">
              <ImageIcon :size="16" />
              <span class="file-name" :title="file.path">{{ file.path }}</span>
              <span class="file-phase">
                {{ filePhases[file.phase] }}
                <b v-if="file.phase === 'sampling'">{{ file.sample }}/3</b>
                <b v-else-if="file.fraction != null">
                  {{ Math.floor(file.fraction * 100) }}%
                </b>
              </span>
            </div>
            <progress
              :value="file.fraction ?? undefined"
              max="1"
              :aria-label="`${file.path} · ${filePhases[file.phase]}`"
            ></progress>
          </li>
        </ul>
        <div class="progress-actions">
          <button
            class="secondary"
            :disabled="busy || job.phase === 'cancelling'"
            @click="modal = 'cancel'"
          >
            <X :size="15" />{{
              stopped
                ? t("结束并查看报告", "Finish and view report")
                : t("取消", "Cancel")
            }}
          </button>
          <button
            v-if="stopped"
            class="primary"
            :disabled="busy"
            @click="action('resume')"
          >
            <Play :size="15" />{{ t("继续压缩", "Resume") }}
          </button>
          <button
            v-else
            class="primary"
            :disabled="busy || job.phase !== 'running'"
            @click="action('pause')"
          >
            <Pause :size="15" />{{ t("暂停", "Pause") }}
          </button>
        </div>
      </template>
      <ReportView
        v-if="view === 'report' && job"
        :job="job"
        :rows="rows"
        @reveal="reveal"
        @export="exportReport"
        @home="home"
      />
      <p v-if="error" class="error" role="alert">{{ error }}</p>
      <p v-if="notice" class="notice" role="status">{{ notice }}</p>
    </main>
    <dialog
      ref="dialog"
      @cancel="modal = null"
      :aria-label="
        modal === 'space'
          ? t('空间预检', 'Disk space check')
          : t('结束任务', 'End session')
      "
    >
      <template v-if="modal === 'space' && folder"
        ><h2>{{ t("Mac 剩余存储空间可能不足", "Disk space may be low") }}</h2>
        <p>
          {{ t("当前可用", "Available") }} {{ size(folder.free) }}，{{
            t("本次预计需要", "estimated need")
          }}
          {{ size(folder.recommended) }}。
        </p>
        <div>
          <button
            class="secondary"
            @click="
              modal = null;
              advanced = true;
            "
          >
            {{ t("去高级选项切换", "Adjust options") }}</button
          ><button class="primary" @click="start(true)">
            {{ t("仍然继续", "Continue anyway") }}
          </button>
        </div></template
      >
      <template v-else-if="modal === 'cancel'"
        ><h2>{{ t("结束这次压缩？", "End this session?") }}</h2>
        <p>
          {{
            t(
              "已完成的文件会保留，你可以查看阶段报告。",
              "Completed files will be kept and included in your report.",
            )
          }}
        </p>
        <div>
          <button class="secondary" @click="modal = null">
            {{ t("返回", "Go back") }}</button
          ><button class="primary" @click="action('cancel')">
            {{ t("结束并查看报告", "End and view report") }}
          </button>
        </div></template
      >
    </dialog>
  </div>
</template>
