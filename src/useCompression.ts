import { computed, onMounted, onUnmounted, reactive, ref } from "vue";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open, save } from "@tauri-apps/plugin-dialog";
import {
  finished,
  type Options,
  type Preview,
  type Row,
  type Snapshot,
} from "./types";
import { appName, labels, message, t } from "./text";

export function useCompression() {
  const view = ref<"home" | "progress" | "report">("home");
  const options = reactive<Options>({
    mode: "everyday",
    output: "mirror",
    speed: "compact",
  });
  const folder = ref<Preview>(),
    job = ref<Snapshot>(),
    rows = ref<Row[]>([]);
  const busy = ref(false),
    scanning = ref(false),
    drag = ref(false),
    error = ref(""),
    modal = ref<"space" | "cancel" | null>(null);
  const advanced = ref(false),
    notice = ref("");
  const canStart = computed(
    () => !!folder.value?.files && !scanning.value && !busy.value,
  );
  let request = 0,
    timer: ReturnType<typeof setTimeout> | undefined,
    disposed = false;
  let unlisten: (() => void) | undefined;
  let unlistenPhase: (() => void) | undefined;
  let refreshId = 0;

  async function select(path: string) {
    const seq = ++request;
    error.value = "";
    scanning.value = true;
    folder.value = undefined;
    try {
      const result = await invoke<Preview>("scan_folder", {
        path,
        inPlace: options.output === "inPlace",
        id: String(seq),
      });
      if (seq === request) folder.value = result;
    } catch (e) {
      if (seq === request) error.value = message(e);
    } finally {
      if (seq === request) scanning.value = false;
    }
  }
  async function choose() {
    if (busy.value) return;
    try {
      const path = await open({ directory: true, multiple: false });
      if (typeof path === "string") await select(path);
    } catch (e) {
      error.value = message(e);
    }
  }
  async function updateOutput(value: Options["output"]) {
    options.output = value;
    if (folder.value) await select(folder.value.root);
  }
  async function refresh() {
    const id = ++refreshId;
    const snapshot = await invoke<Snapshot>("job_status");
    if (id !== refreshId || disposed) return;
    job.value = snapshot;
    if (finished(snapshot.phase)) {
      const result = await invoke<Row[]>("report_rows");
      if (id !== refreshId || disposed) return;
      rows.value = result;
      view.value = "report";
    } else if (snapshot.phase !== "idle") view.value = "progress";
  }
  function poll() {
    clearTimeout(timer);
    if (
      disposed ||
      view.value !== "progress" ||
      ["paused", "lowDisk", "interrupted"].includes(job.value?.phase ?? "")
    )
      return;
    timer = setTimeout(async () => {
      try {
        await refresh();
      } catch (e) {
        error.value = message(e);
      }
      poll();
    }, 350);
  }
  async function start(accepted = false) {
    if (!canStart.value || !folder.value) return;
    const p = folder.value;
    if (!accepted && options.output === "mirror" && p.free < p.recommended) {
      modal.value = "space";
      return;
    }
    busy.value = true;
    error.value = "";
    modal.value = null;
    try {
      await invoke("start_job", {
        id: p.id,
        options: { ...options },
        acceptSpace: accepted,
      });
      await refresh();
      poll();
    } catch (e) {
      if (String(e).includes("spaceWarning")) modal.value = "space";
      else error.value = message(e);
    } finally {
      busy.value = false;
    }
  }
  async function action(value: "pause" | "resume" | "cancel") {
    if (busy.value) return;
    busy.value = true;
    error.value = "";
    modal.value = null;
    try {
      await invoke("job_action", { action: value });
      await refresh();
      poll();
    } catch (e) {
      error.value = message(e);
    } finally {
      busy.value = false;
    }
  }
  async function exportReport() {
    try {
      const path = await save({
        defaultPath: "Plume-report.csv",
        filters: [{ name: "CSV", extensions: ["csv"] }],
      });
      if (!path) return;
      await invoke("export_csv", {
        path,
        headers: [
          t("源文件", "Source"),
          t("状态", "Status"),
          t("原始字节", "Original bytes"),
          t("结果字节", "Result bytes"),
          t("处理说明", "Reason"),
          t("输出文件", "Output"),
          t("技术诊断", "Technical diagnostics"),
        ],
        labels,
      });
      notice.value = t("明细已导出。", "Report exported.");
    } catch (e) {
      error.value = message(e);
    }
  }
  async function reveal(index?: number) {
    try {
      error.value = "";
      await invoke("reveal_output", { index: index ?? null });
    } catch (e) {
      error.value = message(e);
    }
  }
  function home() {
    clearTimeout(timer);
    ++request;
    ++refreshId;
    view.value = "home";
    job.value = undefined;
    folder.value = undefined;
    rows.value = [];
    error.value = "";
    notice.value = "";
    modal.value = null;
  }
  onMounted(async () => {
    if (!isTauri()) return;
    try {
      await getCurrentWindow().setTitle(appName);
      unlistenPhase = await listen("plume-job-updated", async () => {
        if (view.value !== "progress") return;
        try {
          await refresh();
          poll();
        } catch (e) {
          error.value = message(e);
        }
      });
      unlisten = await getCurrentWebview().onDragDropEvent(({ payload }) => {
        if (view.value !== "home" || busy.value) return;
        drag.value = payload.type === "enter" || payload.type === "over";
        if (payload.type === "drop" && payload.paths.length === 1)
          void select(payload.paths[0]);
        else if (payload.type === "drop")
          error.value = t(
            "请一次拖入一个文件夹。",
            "Drop one folder at a time.",
          );
      });
      await refresh();
      poll();
    } catch (e) {
      error.value = message(e);
    }
  });
  onUnmounted(() => {
    disposed = true;
    clearTimeout(timer);
    unlisten?.();
    unlistenPhase?.();
  });
  return {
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
    select,
    updateOutput,
    start,
    action,
    exportReport,
    reveal,
    home,
  };
}
