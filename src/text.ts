export const zh = navigator.language.toLowerCase().startsWith("zh");
export const t = (cn: string, en: string) => (zh ? cn : en);
export const appName = t("轻羽 Plume", "Plume");
export const formatNumber = (n: number) =>
  n.toLocaleString(zh ? "zh-CN" : "en-US");
export function size(n: number) {
  if (n < 1000) return formatNumber(n) + " B";
  const scale = Math.min(4, Math.floor(Math.log(n) / Math.log(1000)));
  return (
    Number((n / 1000 ** scale).toFixed(1)) +
    " " +
    ["B", "KB", "MB", "GB", "TB"][scale]
  );
}
export function time(ms: number) {
  const seconds = Math.floor(ms / 1000);
  const hours = Math.floor(seconds / 3600);
  return [hours || null, Math.floor(seconds / 60) % 60, seconds % 60]
    .filter((n) => n !== null)
    .map((n, i) => (i ? String(n).padStart(2, "0") : String(n)))
    .join(":");
}
export const labels: Record<string, string> = {
  compressed: t("已压缩", "Compressed"),
  kept: t("自动保留", "Kept original"),
  skipped: t("跳过", "Skipped"),
  raw: t(
    "相机底片已原样保留，方便以后调色。",
    "The camera original is intact for future editing.",
  ),
  photoshop: t(
    "已原样保留 Photoshop 工程文件，方便继续编辑图层。",
    "Kept the Photoshop document with its editable layers.",
  ),
  incompletePhotoshop: t(
    "Photoshop 工程文件不完整，已保留现有文件。请从来源重新下载完整原件。",
    "The Photoshop document is incomplete. Kept the available file. Download the full original from its source.",
  ),
  photosLibrary: t(
    "已跳过整个照片图库。可在「照片」中导出要压缩的文件。",
    "Skipped the entire Photos library. Export the files you want to compress from Photos.",
  ),
  layeredTiff: t(
    "已保留分层 TIFF 原件，方便继续编辑图层。",
    "Kept the layered TIFF so its layers remain editable.",
  ),
  pngWorkflow: t(
    "已保留原 PNG 及其中的工作流或提示词，方便日后使用。",
    "Kept the PNG with its embedded workflow or prompt.",
  ),
  androidMotionPhoto: t(
    "这张照片内含一段视频，已保留原件。",
    "This photo contains a video clip. Kept the original.",
  ),
  photoGainMap: t(
    "已原样保留照片中的高光和亮度细节。",
    "Kept the original photo to preserve its HDR highlights.",
  ),
  printColor: t(
    "已保留印刷原稿和其中的印刷色彩。",
    "Kept the original image and its print colors.",
  ),
  modern: t(
    "原图已采用紧凑格式，已原样保留。",
    "The image already uses a compact format.",
  ),
  livePhoto: t(
    "保留原件以维持实况照片配对。",
    "Kept the original to preserve its Live Photo pairing.",
  ),
  unverifiedLivePhoto: t(
    "旧任务中的实况照片配对尚未核实，已保留原件。",
    "Kept the original because its Live Photo pairing was recorded before verification was available.",
  ),
  auxiliary: t(
    "保留原图中的景深或高光信息。",
    "Kept the original depth or highlight information.",
  ),
  multiFrame: t(
    "保留原文件中的所有页面或画面。",
    "Kept every page or frame in the original.",
  ),
  multiTrack: t(
    "保留原视频中的多路画面。",
    "Kept all video tracks in the original.",
  ),
  cameraVideo: t(
    "保留拍摄原片，方便日后编辑。",
    "Kept the camera original for editing.",
  ),
  lowRate: t(
    "视频已经很紧凑，再压缩容易损失细节。",
    "The video is already compact. Re-encoding could lose detail.",
  ),
  sampleLowGain: t(
    "已试压三段视频，合计节省不足 8%，已保留原片。",
    "Three test clips saved less than 8% in total. Kept the original.",
  ),
  sampleLowGain4: t(
    "三个片段合计节省不足 4%，已保留原片。",
    "Three test clips saved less than 4% in total. Kept the original.",
  ),
  sourceVideoTimestamps: t("源画面时间戳冲突，已保留原片。", "Different source pictures share a timestamp. Kept the original."),
  audioTimestamps: t("音轨时间戳冲突，无法按原顺序写入，已跳过。", "Audio timestamps conflict. Skipped to preserve the original timing."),
  videoCover: t("无法完整保留内嵌封面，已保留原片。", "Could not preserve the embedded cover. Kept the original."),
  videoColor: t("无法完整保留原视频的色彩标记，已保留原片。", "Could not preserve the video’s colour information. Kept the original."),
  videoDisplayMatrix: t("无法完整保留画面的方向和位置，已保留原片。", "Kept the original to preserve the picture’s orientation and position."),
  videoDisplayMatrixMkv: t("此视频需要使用 MKV 保存，无法完整保留原画面的方向和位置，已保留原片。", "This video requires Matroska, which could not preserve its full display transform. Kept the original."),
  // Saved reports from earlier versions can still contain this reason.
  videoRateUnknown: t(
    "无法确认视频画面是否适合再次压缩，已保留原片。",
    "Could not determine whether the video should be re-encoded. Kept the original.",
  ),
  subtitleUnsupported: t(
    "压缩输出无法保留这条字幕，已保留含字幕的原片。",
    "Kept the original because the subtitle track could not be carried over.",
  ),
  videoTimecode: t(
    "无法完整保留剪辑用的时间码，已保留原视频。",
    "Kept the original because its editing timecode could not be preserved.",
  ),
  videoTrackUnsupported: t(
    "输出格式无法容纳原视频中的全部轨道，已保留原视频。",
    "Kept the original because the output format cannot carry all its tracks.",
  ),
  alphaVideo: t("保留原视频的透明背景。", "Kept the transparent background."),
  hardwareUnavailable: t(
    "这台 Mac 的硬件编码器当前不可用，已保留原片。",
    "Hardware encoding is unavailable on this Mac. Kept the original.",
  ),
  hdr: t(
    "保留原片的高光与色彩信息。",
    "Kept the original highlight and color information.",
  ),
  lossless: t(
    "已无损压缩并校验还原结果。",
    "Compressed losslessly and verified the decoded result.",
  ),
  credentialsJpeg: t(
    "已无损压缩。还原出的原始 JPEG 与原件逐字节一致，可用于核验内容凭证。",
    "Compressed losslessly. The restored JPEG is byte-identical to the original and retains its Content Credentials.",
  ),
  photo: t(
    "已压缩图片，并核对拍摄信息。",
    "Compressed the image and checked its metadata.",
  ),
  video: t(
    "已压缩视频，并核对画面、音轨及拍摄信息。",
    "Compressed the video and checked its tracks and metadata.",
  ),
  metadata: t(
    "部分拍摄或文件信息无法完整继承，已保留原件。",
    "Some metadata could not be preserved. Kept the original.",
  ),
  quality: t(
    "输出未通过画面完整性校验，已保留原件。",
    "The output did not pass verification. Kept the original.",
  ),
  smallGain: t(
    "节省空间不超过 5%，已保留原件。",
    "Savings were 5% or less. Kept the original.",
  ),
  nonMedia: t(
    "其他类型的文件，按原目录结构保留。",
    "Other file type, retained in its original folder structure.",
  ),
  damaged: t(
    "文件无法读取或解码，已跳过。",
    "The file could not be read or decoded.",
  ),
  link: t(
    "已跳过文件链接，避免处理目录外的内容。",
    "Skipped a link to avoid processing files outside the folder.",
  ),
  encodeFailed: t(
    "此文件未能完成压缩。",
    "The encoder could not finish this file.",
  ),
  fileChanged: t(
    "文件在扫描后发生变化，已跳过。",
    "The file changed after scanning.",
  ),
  nameConflict: t(
    "输出位置出现了同名文件，已保留该文件并跳过写入。",
    "A file appeared at the output path and was kept.",
  ),
  locked: t(
    "文件为只读或正被其他程序锁定，已跳过压缩。",
    "The file is read-only or locked by another application.",
  ),
  fileAccess: t(
    "源文件或输出位置无法访问。",
    "The source or output location could not be accessed.",
  ),
  trashFailed: t(
    "系统未能回收原件，已保留原文件。",
    "The original could not be moved to Trash and was kept.",
  ),
};
export function message(err: unknown) {
  const value = String(err);
  const errors: Record<string, string> = {
    finderFileMissing: t("找不到这个文件。它可能已被移动或删除。", "This file could not be located. It may have been moved or deleted."),
    selectFolder: t("请选择一个文件夹。", "Choose a folder to continue."),
    photosLibraryFolder: t(
      "请先在「照片」中导出要压缩的文件，再选择导出的文件夹。",
      "Export the files from Photos, then select the export folder.",
    ),
    livePhotoScan: t(
      "无法核对实况照片的配对信息，请重新扫描。",
      "Could not check Live Photo pairing. Scan the folder again.",
    ),
    scanChanged: t("文件夹已变化，请重新选择。", "Select the folder again."),
    folderAccess: t(
      "无法读取此文件夹，请检查访问权限。",
      "Cannot read this folder. Check its permissions.",
    ),
    folderWrite: t(
      "输出位置没有写入权限，请选择其他位置或调整权限。",
      "The output location is not writable. Check permissions or choose another folder.",
    ),
    emptyFolder: t(
      "文件夹中没有可处理的文件。",
      "This folder contains no files.",
    ),
    lowDisk: t(
      "目标磁盘剩余空间低于 3 GB。请先释放空间。",
      "Less than 3 GB is available. Free up storage to continue.",
    ),
    enginesMissing: t(
      "安装包中的媒体工具不完整，请重新安装轻羽。",
      "Media tools are missing. Reinstall Plume.",
    ),
    folderChanged: t(
      "原目录或输出目录已移动，请放回原位置后继续。",
      "Restore the source and output folders to their original locations.",
    ),
    pendingTransaction: t(
      "文件发布尚未完成。请检查输出目录的权限后继续。",
      "A file is awaiting recovery. Check output permissions and resume.",
    ),
  };
  const key = Object.keys(errors).find((k) => value.includes(k));
  return key
    ? errors[key]
    : t(
        "操作未完成，请检查文件夹权限和磁盘空间。",
        "Could not complete the operation. Check folder access and available storage.",
      );
}
