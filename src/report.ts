import { labels, t } from "./text";
import type { MediaKind, Row, Status } from "./types";

export const buckets = ["compressedVideo", "compressedImage", "keptMedia", "other"] as const;
export type Bucket = typeof buckets[number];
export const bucketLabels: Record<Bucket, string> = {
  compressedVideo: t("已压缩视频", "Compressed videos"),
  compressedImage: t("已压缩图片", "Compressed images"),
  keptMedia: t("保留的媒体文件", "Kept media"),
  other: t("跳过及非媒体文件", "Skipped and other files"),
};
export function bucketOf(row: Row): Bucket {
  if (row.status === "skipped" || row.mediaKind === "other") return "other";
  if (row.status === "kept") return "keptMedia";
  return row.mediaKind === "video" ? "compressedVideo" : "compressedImage";
}

const reasonNames: Record<string, string> = {
  smallGain: t("节省不超过 5%", "Savings ≤ 5%"),
  lowRate: t("低码率保护", "Low bitrate"),
  sampleLowGain: t("试压节省不足 8%", "Trial savings < 8%"),
  sampleLowGain4: t("试压节省不足 4%", "Trial savings < 4%"),
  videoTimecode: t("时间码保护", "Editing timecode"),
  raw: t("相机底片", "Camera negative"),
  photoshop: t("可编辑图层", "Editable layers"),
  incompletePhotoshop: t("工程文件不完整", "Incomplete document"),
  photosLibrary: t("照片图库", "Photos library"),
  layeredTiff: t("多图层 TIFF", "Layered TIFF"),
  pngWorkflow: t("内嵌工作流", "Embedded workflow"),
  androidMotionPhoto: t("动态照片", "Motion photo"),
  photoGainMap: t("照片高光", "HDR gain map"),
  printColor: t("印刷色彩", "Print colors"),
  modern: t("紧凑图像格式", "Compact image format"),
  livePhoto: t("实况照片配对", "Live Photo pair"),
  unverifiedLivePhoto: t("配对待核实", "Unverified pairing"),
  auxiliary: t("景深与高光", "Depth and highlights"),
  multiFrame: t("多帧图像", "Multiple frames"),
  multiTrack: t("多路画面", "Multiple video tracks"),
  cameraVideo: t("拍摄原片", "Camera original"),
  sourceVideoTimestamps: t("画面时间戳冲突", "Video timing conflict"),
  audioTimestamps: t("音轨时间戳冲突", "Audio timing conflict"),
  videoCover: t("内嵌封面", "Embedded cover"),
  videoColor: t("视频色彩标记", "Video color tags"),
  videoDisplayMatrix: t("画面方向与位置", "Picture transform"),
  videoDisplayMatrixMkv: t("封装方向限制", "Container transform"),
  videoRateUnknown: t("画面码率未知", "Unknown video bitrate"),
  subtitleUnsupported: t("字幕保护", "Subtitles"),
  videoTrackUnsupported: t("特殊轨道", "Additional tracks"),
  alphaVideo: t("透明背景", "Transparency"),
  hardwareUnavailable: t("硬件编码不可用", "Encoder unavailable"),
  hdr: t("高光与色彩", "HDR colors"),
  metadata: t("文件信息保护", "Metadata protection"),
  quality: t("画面校验", "Picture verification"),
  nonMedia: t("非媒体文件", "Non-media file"),
  damaged: t("文件损坏或无法读取", "Damaged or unreadable"),
  link: t("文件链接", "File link"),
  encodeFailed: t("编码失败", "Encoding failed"),
  fileChanged: t("源文件已变化", "Source changed"),
  nameConflict: t("输出文件重名", "Name conflict"),
  locked: t("只读或被占用", "Read-only or locked"),
  fileAccess: t("文件访问受限", "File access"),
  trashFailed: t("原件回收失败", "Trash unavailable"),
};
export const reasonName = (reason: string) => reasonNames[reason] ?? labels[reason] ?? reason;
export const savedBytes = (r: Row) => r.before - r.after;
export const savingRatio = (r: Row) => r.before > 0 ? savedBytes(r) / r.before : 0;
export const comparable = (r: Row) => r.status === "compressed" && r.mediaKind !== "other" && !!r.result;

export const sortNames = {
  scan: t("扫描顺序", "Scan order"),
  savings: t("节省空间从大到小", "Most space saved"),
  ratio: t("压缩率从高到低", "Highest savings rate"),
  size: t("源文件从大到小", "Largest originals"),
  status: t("异常与跳过优先", "Skipped and kept first"),
};
export type Sort = keyof typeof sortNames;
const statusRank: Record<Status, number> = { skipped: 0, kept: 1, compressed: 2 };
export function compareRows(a: Row, b: Row, sort: Sort) {
  let order = 0;
  switch (sort) {
    case "savings":
      order = Number(b.status === "compressed") - Number(a.status === "compressed") || savedBytes(b) - savedBytes(a);
      break;
    case "ratio": order = savingRatio(b) - savingRatio(a); break;
    case "size": order = b.before - a.before; break;
    case "status": order = statusRank[a.status] - statusRank[b.status]; break;
  }
  return order || a.index - b.index;
}

export function countReasons(rows: Row[]) {
  const counts = new Map<string, number>();
  for (const row of rows) counts.set(row.reason, (counts.get(row.reason) ?? 0) + 1);
  return [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
}
export function spaceGroups(rows: Row[]) {
  const groups = Object.fromEntries(buckets.map(key => [key, { key, count: 0, before: 0, after: 0 }])) as
    Record<Bucket, { key: Bucket; count: number; before: number; after: number }>;
  for (const row of rows) {
    const item = groups[bucketOf(row)];
    item.count++;
    item.before += row.before;
    item.after += row.after;
  }
  return buckets.map(key => groups[key]);
}

// Use the union of file processing intervals so parallel image jobs share wall time.
function busyMs(rows: Row[]) {
  const spans = rows.flatMap(r => r.processing && r.processing.durationMs > 0 ? [r.processing] : []);
  if (spans.length !== rows.length) return null;
  spans.sort((a, b) => a.startedMs - b.startedMs);
  let total = 0, end = 0;
  for (const { startedMs, durationMs } of spans) {
    const nextEnd = startedMs + durationMs;
    total += Math.max(0, nextEnd - Math.max(end, startedMs));
    end = Math.max(end, nextEnd);
  }
  return total;
}

export function mediaStats(rows: Row[], kind: Exclude<MediaKind, "other">) {
  const media = rows.filter(r => r.mediaKind === kind && r.status !== "skipped");
  let before = 0, after = 0, ratios = 0, measured = 0;
  for (const row of media) {
    before += row.before;
    after += row.after;
    if (row.before > 0) { ratios += savingRatio(row); measured++; }
  }
  const ms = busyMs(media);
  return {
    kind, count: media.length, before, after,
    meanSaving: measured ? ratios / measured : null,
    speed: ms ? (kind === "image" ? media.length : before / 1_000_000) * 1000 / ms : null,
  };
}

const protectionGroups = [
  { label: reasonName("smallGain"), reasons: ["smallGain"] },
  { label: reasonName("lowRate"), reasons: ["lowRate"] },
  { label: t("试压收益低", "Low trial savings"), reasons: ["sampleLowGain", "sampleLowGain4"] },
  { label: t("原片与编辑功能保护", "Originals and editing features"), reasons: ["raw", "photoshop", "incompletePhotoshop", "layeredTiff", "pngWorkflow", "livePhoto", "unverifiedLivePhoto", "androidMotionPhoto", "cameraVideo", "videoTimecode", "multiFrame", "multiTrack", "subtitleUnsupported", "videoTrackUnsupported"] },
  { label: t("画面与文件信息保护", "Picture and metadata protection"), reasons: ["quality", "metadata", "hdr", "printColor", "photoGainMap", "auxiliary", "sourceVideoTimestamps", "videoCover", "videoColor", "videoDisplayMatrix", "videoDisplayMatrixMkv", "alphaVideo"] },
];
export function protectionStats(rows: Row[]) {
  const groups = [...protectionGroups, { label: t("其他保留原因", "Other reasons"), reasons: [] }].map(
    (group, index) => ({ label: group.label, index, count: 0 }),
  );
  for (const row of rows) {
    if (row.status !== "kept") continue;
    const index = protectionGroups.findIndex(g => g.reasons.includes(row.reason));
    groups[index < 0 ? groups.length - 1 : index]!.count++;
  }
  return groups.filter(group => group.count > 0);
}
