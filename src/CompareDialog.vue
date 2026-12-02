<script setup lang="ts">
import { invoke } from "@tauri-apps/api/core";
import { ChevronsLeftRight, LoaderCircle, Pause, Play, X } from "@lucide/vue";
import { computed, nextTick, onMounted, onUnmounted, ref, watch } from "vue";
import { size, t, time } from "./text";
import type { Row } from "./types";

type Review = { id: string; video: boolean; compatible: boolean; animated: boolean };
const props = defineProps<{ samples: Row[] }>();
const emit = defineEmits<{ close: [] }>();
const dialog = ref<HTMLDialogElement>();
const stage = ref<HTMLDivElement>();
const original = ref<HTMLImageElement>(), result = ref<HTMLImageElement>();
const originalVideo = ref<HTMLVideoElement>(), resultVideo = ref<HTMLVideoElement>();
const canvas = ref<HTMLCanvasElement>();
const selected = ref(props.samples[0]!.index);
const row = computed(() => props.samples.find((entry) => entry.index === selected.value)!);
const review = ref<Review>(), urls = ref<string[]>([]);
const busy = ref(true), error = ref(""), score = ref<number>(), scoring = ref(false);
const loaded = ref(0), heat = ref(false);
const divider = ref(50), zoom = ref(100), pan = ref({ x: 0, y: 0 });
const duration = ref(0), position = ref(0), playing = ref(false);
const zoomStyle = computed(() => ({
  transform: `translate(${pan.value.x}px, ${pan.value.y}px) scale(${zoom.value / 100})`,
}));
const sameSize = computed(() => loaded.value >= 2
  && original.value?.naturalWidth === result.value?.naturalWidth
  && original.value?.naturalHeight === result.value?.naturalHeight);
const errors: Record<string, string> = {
  reviewOriginal: t("找不到可核对的原件。原件可能已移动或从废纸篓清除。", "The original is unavailable. It may have been moved or removed from Trash."),
  reviewOutput: t("压缩结果已移动或发生变化。", "The compressed file was moved or changed."),
  reviewImage: t("无法显示这对图片。", "This image pair could not be displayed."),
  reviewVideo: t("无法播放这对视频。", "This video pair could not be played."),
};
let revision = 0, rendered = false;

function dispose() {
  pause();
  if (review.value) void invoke("close_review", { id: review.value.id }).catch(() => {});
  review.value = undefined;
  for (const url of urls.value) if (url.startsWith("blob:")) URL.revokeObjectURL(url);
  urls.value = [];
}

async function load(compatible = false) {
  const serial = ++revision;
  dispose();
  busy.value = true;
  error.value = "";
  loaded.value = duration.value = position.value = 0;
  divider.value = 50;
  zoom.value = 100;
  pan.value = { x: 0, y: 0 };
  score.value = undefined;
  heat.value = rendered = scoring.value = false;
  try {
    const item = await invoke<Review>("open_review", { index: selected.value, compatible });
    if (serial !== revision) {
      await invoke("close_review", { id: item.id });
      return;
    }
    review.value = item;
    if (item.video) {
      urls.value = [0, 1].map((side) => `plume-review://localhost/${item.id}/${side}`);
    } else {
      const images = await Promise.all([0, 1].map(
        (side) => invoke<ArrayBuffer>("review_image", { id: item.id, side }),
      ));
      if (serial !== revision) return;
      urls.value = images.map((bytes) => URL.createObjectURL(new Blob([bytes], { type: "image/png" })));
      scoring.value = true;
      void invoke<number>("score_review", { id: item.id })
        .then((value) => { if (serial === revision) score.value = value; })
        .catch(() => {})
        .finally(() => { if (serial === revision) scoring.value = false; });
    }
  } catch (cause) {
    if (serial === revision) {
      dispose();
      error.value = errors[String(cause)] ?? t("无法打开这项抽检。", "Unable to open this comparison.");
    }
  } finally {
    if (serial === revision) busy.value = false;
  }
}

function imageFailed() {
  if (!urls.value.length) return;
  dispose();
  error.value = errors.reviewImage!;
}

const palette = [[0, 0, 0], [32, 70, 215], [31, 179, 130], [255, 224, 69], [248, 67, 45]];
async function showHeat() {
  if (!sameSize.value) return;
  heat.value = true;
  if (rendered) return;
  const serial = revision;
  await nextTick();
  const a = original.value, b = result.value, target = canvas.value;
  if (serial !== revision || !a || !b || !target) return;
  const w = target.width = a.naturalWidth, h = target.height = a.naturalHeight;
  const ctx = target.getContext("2d", { willReadFrequently: true });
  if (!ctx) { heat.value = false; return; }
  ctx.drawImage(a, 0, 0);
  const before = ctx.getImageData(0, 0, w, h).data;
  ctx.clearRect(0, 0, w, h);
  ctx.drawImage(b, 0, 0);
  const after = ctx.getImageData(0, 0, w, h);
  for (let i = 0; i < before.length; i += 4) {
    const aAlpha = before[i + 3]! / 255, bAlpha = after.data[i + 3]! / 255;
    let delta = Math.abs(aAlpha - bAlpha) * 255;
    for (let c = 0; c < 3; c++) {
      delta = Math.max(delta, Math.abs(before[i + c]! * aAlpha - after.data[i + c]! * bAlpha));
    }
    const level = Math.min(4, delta * 40 / 255);
    const stop = Math.min(3, Math.floor(level)), fraction = level - stop;
    for (let c = 0; c < 3; c++) {
      after.data[i + c] = palette[stop]![c]! * (1 - fraction) + palette[stop + 1]![c]! * fraction;
    }
    after.data[i + 3] = 255;
  }
  ctx.putImageData(after, 0, 0);
  rendered = true;
}

const clamp = (v: number, min: number, max: number) => Math.max(min, Math.min(max, v));
let drag: { id: number; split: boolean; x: number; y: number; left: number; top: number } | undefined;
function pointerDown(event: PointerEvent) {
  if (!stage.value || event.button !== 0 || !urls.value.length) return;
  const split = !heat.value && (zoom.value === 100 || (event.target as HTMLElement).closest(".split-handle"));
  if (!split && zoom.value === 100) return;
  drag = { id: event.pointerId, split: Boolean(split), x: event.clientX, y: event.clientY, left: pan.value.x, top: pan.value.y };
  stage.value.setPointerCapture(event.pointerId);
  pointerMove(event);
}
function pointerMove(event: PointerEvent) {
  if (!drag || event.pointerId !== drag.id || !stage.value) return;
  const rect = stage.value.getBoundingClientRect();
  if (drag.split) {
    divider.value = clamp(100 * (event.clientX - rect.left) / rect.width, 0, 100);
  } else {
    const x = rect.width * (zoom.value / 100 - 1) / 2, y = rect.height * (zoom.value / 100 - 1) / 2;
    pan.value = { x: clamp(drag.left + event.clientX - drag.x, -x, x), y: clamp(drag.top + event.clientY - drag.y, -y, y) };
  }
}
function splitKey(event: KeyboardEvent) {
  const value = { ArrowLeft: divider.value - 2, ArrowRight: divider.value + 2, Home: 0, End: 100 }[event.key];
  if (value !== undefined) {
    event.preventDefault();
    divider.value = clamp(value, 0, 100);
  }
}

function readyVideo() {
  const a = originalVideo.value?.duration, b = resultVideo.value?.duration;
  if (a && b && Number.isFinite(a) && Number.isFinite(b)) duration.value = Math.min(a, b);
}
function seek(value: number) {
  position.value = clamp(value, 0, duration.value);
  for (const video of [originalVideo.value, resultVideo.value]) if (video) video.currentTime = position.value;
}
function pause() {
  playing.value = false;
  originalVideo.value?.pause();
  resultVideo.value?.pause();
}
function sync() {
  const a = originalVideo.value, b = resultVideo.value;
  if (!a || !b || !duration.value) return;
  position.value = Math.min(a.currentTime, duration.value);
  if (position.value >= duration.value) pause();
  else if (playing.value && !b.seeking && Math.abs(a.currentTime - b.currentTime) > 0.09) b.currentTime = a.currentTime;
}
function videoFailed() {
  if (!review.value?.video || busy.value) return;
  if (!review.value.compatible) void load(true);
  else {
    dispose();
    error.value = errors.reviewVideo!;
  }
}
async function togglePlayback() {
  const a = originalVideo.value, b = resultVideo.value, serial = revision;
  if (!a || !b || !duration.value) return;
  if (playing.value) { pause(); return; }
  seek(position.value >= duration.value - 0.05 ? 0 : position.value);
  playing.value = true;
  try { await Promise.all([a.play(), b.play()]); }
  catch { if (serial === revision && playing.value) videoFailed(); }
}
watch(selected, () => void load());
watch(zoom, () => { pan.value = { x: 0, y: 0 }; });
onMounted(() => { dialog.value?.showModal(); void load(); });
onUnmounted(() => { revision++; dispose(); });
</script>

<template>
  <dialog ref="dialog" class="comparison" aria-labelledby="review-title" @close="emit('close')">
    <header class="review-header">
      <div class="review-title">
        <h2 id="review-title">{{ t("画质抽检", "Review quality") }}</h2>
        <span>{{ size(row.before) }} → {{ size(row.after) }}</span>
      </div>
      <button class="text-button close-review" :aria-label="t('关闭抽检', 'Close review')" @click="dialog?.close()"><X :size="19" /></button>
    </header>
    <div class="review-tools">
      <select v-model="selected" :aria-label="t('抽检样本', 'Review sample')">
        <option v-for="sample in samples" :key="sample.index" :value="sample.index">{{ sample.file }}</option>
      </select>
      <div v-if="review && !review.video" class="review-switch">
        <button :aria-pressed="!heat" @click="heat = false">{{ t("卷帘", "Wipe") }}</button>
        <button :aria-pressed="heat" :disabled="!sameSize" @click="showHeat">{{ t("差异热力图", "Heatmap") }}</button>
      </div>
    </div>
    <div
      ref="stage" class="review-stage" :class="{ zoomed: zoom > 100 }" :aria-busy="busy"
      @pointerdown="pointerDown" @pointermove="pointerMove" @lostpointercapture="drag = undefined"
    >
      <div v-if="busy || error" class="review-status" role="status">
        <LoaderCircle v-if="busy" class="spin" :size="21" />
        {{ error || t("正在准备预览…", "Preparing preview…") }}
      </div>
      <template v-else-if="urls.length">
        <div v-show="!heat" class="review-layer" :style="{ clipPath: 'inset(0 0 0 ' + divider + '%)' }">
          <video v-if="review?.video" :key="urls[1]" ref="resultVideo" :src="urls[1]" :style="zoomStyle"
            muted playsinline preload="auto" @loadedmetadata="readyVideo" @error="videoFailed" @ended="pause" />
          <img v-else ref="result" :src="urls[1]" :style="zoomStyle"
            :alt="t('压缩结果', 'Compressed image')" draggable="false" @load="loaded++" @error="imageFailed" />
        </div>
        <div v-show="!heat" class="review-layer" :style="{ clipPath: 'inset(0 ' + (100 - divider) + '% 0 0)' }">
          <video v-if="review?.video" :key="urls[0]" ref="originalVideo" :src="urls[0]" :style="zoomStyle"
            muted playsinline preload="auto" @loadedmetadata="readyVideo" @timeupdate="sync" @error="videoFailed" @ended="pause" />
          <img v-else ref="original" :src="urls[0]" :style="zoomStyle"
            :alt="t('原件', 'Original image')" draggable="false" @load="loaded++" @error="imageFailed" />
        </div>
        <template v-if="!heat">
          <span class="view-label original-label">{{ t("原件", "Original") }}</span>
          <span class="view-label result-label">{{ t("压缩后", "Compressed") }}</span>
          <div class="split-handle" :style="{ left: divider + '%' }" role="slider" tabindex="0"
            :aria-label="t('对比分割线', 'Comparison divider')" aria-valuemin="0" aria-valuemax="100"
            :aria-valuenow="Math.round(divider)" @keydown="splitKey"><ChevronsLeftRight :size="18" /></div>
        </template>
        <canvas v-show="heat" ref="canvas" :style="zoomStyle" :aria-label="t('差异热力图', 'Pixel difference heatmap')" />
      </template>
    </div>
    <div v-if="urls.length" class="review-footer">
      <div v-if="review?.video" class="video-controls">
        <button class="secondary" :disabled="!duration" @click="togglePlayback"
          :aria-label="playing ? t('暂停', 'Pause') : t('播放', 'Play')">
          <Pause v-if="playing" :size="15" /><Play v-else :size="15" />
        </button>
        <input type="range" min="0" :max="duration" step="0.01" :value="position" :disabled="!duration"
          :aria-label="t('两段视频的播放进度', 'Playback position for both videos')"
          @input="seek(Number(($event.target as HTMLInputElement).value))" />
        <span>{{ time(position * 1000) }} / {{ time(duration * 1000) }}</span>
      </div>
      <div v-else class="review-meta" aria-live="polite">
        <b v-if="score !== undefined" :title="t('按当前预览分辨率计算', 'Scored at preview resolution')">{{ t("画质评分", "Quality score") }} · {{ score.toFixed(1) }}</b>
        <span v-else-if="scoring">{{ t("正在评分…", "Scoring…") }}</span>
        <span v-if="review?.animated">{{ t("动图首帧", "First frame") }}</span>
        <span v-if="heat" class="heat-legend" :aria-label="t('差异由低至高，放大十倍', 'Differences from low to high, amplified tenfold')">
          {{ t("差异 ×10", "Difference ×10") }} <i></i>
        </span>
        <span v-if="loaded >= 2 && !sameSize">{{ t("显示尺寸不同，无法生成热力图。", "Display sizes differ. Heatmap is unavailable.") }}</span>
      </div>
      <label class="zoom-control">
        {{ t("缩放", "Zoom") }}
        <input v-model.number="zoom" type="range" min="100" max="400" step="25" />
        <span>{{ zoom }}%</span>
      </label>
    </div>
    <p v-if="review?.compatible && urls.length" class="compatibility-note">
      {{ t("兼容预览使用片头最多 12 秒。", "Compatibility preview uses the first 12 seconds.") }}
    </p>
  </dialog>
</template>

<style scoped>
.comparison {
  width: min(1100px, calc(100% - 40px)); max-width: none;
  max-height: calc(100% - 32px); padding: 16px; margin: auto;
  color: var(--ink); background: #f9faf6;
}
.review-header, .review-title, .review-tools, .review-footer, .review-meta, .video-controls, .zoom-control, .heat-legend {
  display: flex; align-items: center; gap: 10px;
}
.review-header, .review-tools, .review-footer { justify-content: space-between; }
.review-title h2 { font-size: 19px; }
.review-title span, .review-meta, .zoom-control, .video-controls, .compatibility-note { color: var(--muted); font-size: 12px; }
.close-review { padding: 6px; }
.review-tools { margin: 10px 0; }
.review-tools select { min-width: 0; flex: 1; max-width: 470px; border: 1px solid var(--line); border-radius: 8px; padding: 6px 8px; }
.review-switch { flex-shrink: 0; display: flex; gap: 2px; border-radius: 8px; padding: 2px; background: var(--pale); }
.review-switch button { font-size: 12px; padding: 5px 9px; border-radius: 6px; }
.review-switch button[aria-pressed="true"] { background: white; box-shadow: 0 1px 3px #20332a26; }
.review-switch button:disabled { opacity: .45; }
.review-stage {
  position: relative; height: clamp(225px, 63vh, 710px); overflow: hidden; isolation: isolate;
  background: #1e2623 conic-gradient(#28312c 25%, #1e2623 0 50%, #28312c 0 75%, #1e2623 0) 0 0 / 24px 24px;
  border-radius: 10px; touch-action: none; user-select: none; cursor: col-resize; margin-top: 0;
}
.review-stage.zoomed { cursor: grab; }
.review-stage.zoomed:active { cursor: grabbing; }
.review-layer, .review-stage :is(img, video, canvas), .review-status { position: absolute; inset: 0; width: 100%; height: 100%; }
.review-stage :is(img, video, canvas) { object-fit: contain; pointer-events: none; image-orientation: from-image; }
.review-status { display: flex; align-items: center; justify-content: center; gap: 9px; padding: 20px; text-align: center; color: #edf4e9; cursor: default; }
.view-label { position: absolute; top: 12px; pointer-events: none; color: #fff; font-size: 12px; border-radius: 5px; padding: 4px 7px; background: #17201ddb; }
.original-label { left: 12px; } .result-label { right: 12px; }
.split-handle { position: absolute; top: 0; bottom: 0; width: 34px; transform: translateX(-50%); display: grid; place-items: center; color: #17201d; cursor: ew-resize; }
.split-handle::before { content: ""; position: absolute; top: 0; bottom: 0; width: 2px; left: calc(50% - 1px); background: #eff7eb; box-shadow: 0 0 5px #1e262360; pointer-events: none; }
.split-handle svg { position: relative; background: #f9faf6; box-sizing: content-box; padding: 6px; border-radius: 50%; box-shadow: 0 1px 6px #16201a70; pointer-events: none; }
.review-footer { min-height: 38px; margin-top: 8px; flex-wrap: wrap; }
.review-meta { flex-wrap: wrap; }
.review-meta b { background: var(--pale); color: var(--green); border-radius: 6px; padding: 4px 7px; }
.heat-legend i { height: 7px; width: 65px; border-radius: 4px; background: linear-gradient(90deg, black, #2046d7, #1fb382, #ffe045, #f8432d); }
.video-controls { flex: 1; min-width: 205px; }
.video-controls input { flex: 1; min-width: 60px; }
.video-controls button { padding: 5px 8px; }
.zoom-control { margin-left: auto; }
.zoom-control input { width: 84px; }
.zoom-control span { min-width: 36px; }
.review-footer input { accent-color: var(--green); }
.compatibility-note { margin-top: 2px; }
</style>
