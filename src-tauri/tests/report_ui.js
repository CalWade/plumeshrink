// Injected by report_webview.swift into the compiled app in an offscreen WKWebView.
(() => {
  const scenario = new URL(location.href).searchParams.get("case");
  Object.defineProperty(navigator, "language", { value: scenario === "hundred" ? "en-US" : "zh-CN" });
  const count = { mixed: 724, legacy: 9, hundred: 100, "hundred-one": 101, "one-gb": 1,
    "under-one-gb": 1, empty: 0, "non-media": 3, "skipped-media": 3, "zero-bytes": 1 }[scenario];
  const lanes = [
    ["image", "compressed", "photo"], ["video", "compressed", "video"],
    ["video", "kept", "lowRate"], ["video", "kept", "smallGain"], ["image", "kept", "raw"],
    ["other", "skipped", "nonMedia"], ["video", "skipped", "damaged"],
    ["video", "kept", "videoTimecode"], ["image", "compressed", "photo"],
  ];
  const rows = Array.from({ length: count }, (_, index) => {
    const [mediaKind, status, reason] = scenario === "non-media" ? ["other", "skipped", "nonMedia"] :
      scenario === "skipped-media" ? ["video", "skipped", "damaged"] : lanes[index % lanes.length];
    const before = scenario === "zero-bytes" ? 0 : scenario === "legacy" ? 10000 : (index % 17 + 1) * 8_000_000;
    const after = status === "compressed" ? Math.round(before * (0.1 + index % 5 / 10)) : before;
    const file = "目录/" + String(index).padStart(3, "0") + "-" + reason + ".cache";
    return { index, file, result: status === "compressed" ? "成品/" + index + (mediaKind === "image" ? ".avif" : ".mp4") : reason === "damaged" ? null : file,
      mediaKind, status, reason, before, after,
      processing: scenario === "legacy" ? undefined : { startedMs: Math.floor(index / 9) * 2000, durationMs: 1000 },
      diagnostics: mediaKind === "video" ? { profile: "AV1", stage: "admission", audioCopyRetries: [] } : undefined };
  });
  if (scenario === "one-gb" || scenario === "under-one-gb") {
    rows[0].before = 2_000_000_000;
    rows[0].after = scenario === "one-gb" ? 1_000_000_000 : 1_000_000_001;
  }
  const sum = (items, column) => items.reduce((a, r) => a + r[column], 0);
  const byStatus = s => rows.filter(r => r.status === s);
  const saved = r => r.before - r.after;
  const job = { phase: ["mixed", "empty"].includes(scenario) ? "cancelled" : "finished",
    options: { mode: "everyday", speed: "compact", output: scenario === "legacy" ? "inPlace" : "mirror" },
    current: [], elapsedMs: 180000, completed: count, total: count, compressed: byStatus("compressed").length,
    skipped: byStatus("skipped").length, kept: byStatus("kept").length, processed: sum(rows, "before"), saved: sum(rows, "before") - sum(rows, "after") };
  const calls = [];
  let id = 0;
  window.isTauri = true;
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { label: "main" } },
    transformCallback: () => ++id,
    invoke: async (cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === "job_status") return job;
      if (cmd === "report_rows") return [...rows].reverse();
      if (cmd === "open_review") return { id: "test", video: false };
      if (cmd === "review_image") {
        const canvas = document.createElement("canvas");
        canvas.width = canvas.height = 2;
        return Uint8Array.from(atob(canvas.toDataURL().split(",")[1]), c => c.charCodeAt(0)).buffer;
      }
      if (cmd === "score_review") return 96;
      return ++id;
    },
  };
  const $ = s => document.querySelector(s);
  const all = s => Array.from(document.querySelectorAll(s));
  const tick = () => Promise.resolve();
  const wait = async fn => {
    await tick();
    for (let i = 0; i < 100; i++) {
      if (fn()) return;
      await new Promise(r => setTimeout(r, 15));
    }
    throw Error("Timed out waiting for " + fn);
  };
  const check = (ok, msg) => { if (!ok) throw Error(msg); };
  const entries = () => all(".file-viewport tbody tr").map(tr => tr.querySelector(".file-path").firstChild.textContent.trim());
  const rect = selector => $(selector).getBoundingClientRect();
  const key = (el, value) => el.dispatchEvent(new KeyboardEvent("keydown", { key: value, bubbles: true, cancelable: true }));
  const sortKeys = ["scan", "savings", "ratio", "size", "status"];
  const sortItems = () => all("#file-sort-menu [role=menuitemradio]");
  async function openSort() {
    $(".sort-trigger").click();
    await wait(() => sortItems().length === sortKeys.length);
    await tick();
  }
  async function chooseSort(order) {
    await openSort();
    sortItems()[sortKeys.indexOf(order)].click();
    await tick();
    check(!$("#file-sort-menu"), "menu closes after choosing " + order);
  }
  function checkToolbar() {
    const controls = ["#file-details-title", ".segments", ".file-search", ".sort-trigger"].map(rect);
    const center = box => box.top + box.height / 2;
    check(controls.every(box => Math.abs(center(box) - center(controls[0])) < 2), "single toolbar row at " + window.innerWidth);
    check(controls.every((box, i) => !i || box.left >= controls[i-1].right), "toolbar controls have distinct click targets");
    const pills = $(".segments");
    check(pills.scrollWidth <= pills.clientWidth + 1, "all status pills fit at " + window.innerWidth);
    check(!$(".file-toolbar select"), "custom sort control");
  }
  async function checkMenu() {
    await openSort();
    const items = sortItems();
    const selected = items[0];
    check(selected.getAttribute("aria-checked") === "true" && selected.querySelector("svg"), "scan order bears checkmark");
    const menu = rect("#file-sort-menu"), trigger = rect(".sort-trigger");
    check(menu.left >= 0 && menu.right <= innerWidth + 1 && menu.top >= 0 && menu.bottom <= innerHeight, "sort menu fits window");
    check(menu.top >= trigger.bottom || menu.bottom <= trigger.top, "sort menu clears trigger");
    if (innerHeight === 600 && scenario === "hundred") check(menu.bottom <= trigger.top, "narrow menu opens above toolbar");
    key(selected, "End");
    check(document.activeElement === items[4], "End focuses final option");
    key(items[4], "Home");
    key(selected, "ArrowDown");
    check(document.activeElement === items[1], "arrows move focus");
    key(items[1], "Enter"); await tick();
    check(!$("#file-sort-menu") && document.activeElement === $(".sort-trigger"), "keyboard selection restores trigger focus");
    key($(".sort-trigger"), "ArrowUp"); await wait(() => sortItems().length);
    check(sortItems()[1].getAttribute("aria-checked") === "true", "keyboard choice persisted");
    key(sortItems()[1], "Escape"); await tick();
    check(!$("#file-sort-menu") && document.activeElement === $(".sort-trigger"), "Escape closes menu");
    await openSort(); key(sortItems()[1], "Tab"); await tick();
    check(!$("#file-sort-menu"), "Tab leaves menu");
    await openSort();
    $(".file-search").dispatchEvent(new Event("pointerdown", { bubbles: true })); await tick();
    check(!$("#file-sort-menu"), "outside click dismisses menu");
    await chooseSort("scan");
  }
  async function change(selector, value, event) {
    const el = $(selector); el.value = value; el.dispatchEvent(new Event(event, { bubbles: true })); await tick();
  }
  const pill = async n => { all(".segments button")[n].click(); await tick(); };
  async function run() {
    await wait(() => $(".report-files"));
    const toggle = $(".result-summary .dashboard-toggle");
    check(toggle && !$(".dashboard") && toggle.getAttribute("aria-expanded") === "false", "dashboard initially closed inside savings card");
    check($(".sort-trigger").getAttribute("aria-label").includes(scenario === "hundred" ? "Scan order" : "扫描顺序"), "default scan order");
    checkToolbar();
    check(entries().length === (count > 100 ? 80 : count), "100/101 rendering boundary");
    check(entries().every((file, i) => file === rows[i].file), "scan index wins over completion order");
    const heading = rect(".report-intro h1");
    if (job.phase === "cancelled") check($(".report-intro h1").textContent === "阶段报告", "partial report heading");
    const titleStable = () => {
      const now = rect(".report-intro h1");
      return Math.abs(now.top - heading.top) < 1 && now.top >= rect(".appbar").bottom &&
        now.bottom <= rect(".report-body").top && window.scrollY === 0;
    };
    const overviewTop = rect(".result-summary").top;
    for (let n = 0; n < 3; n++) {
      toggle.click(); await tick();
      check(titleStable() && Math.abs(rect(".result-summary").top - overviewTop) < 1, "disclosure does not scroll the page");
      check(toggle.getAttribute("aria-expanded") === String(n % 2 === 0), "disclosure state matches panel");
    }
    checkToolbar();
    check(!$(".reason-filters"), "no secondary controls for all files");
    check(document.documentElement.scrollWidth <= window.innerWidth + 1, "horizontal overflow at window width " + window.innerWidth);
    check(Boolean($(".equivalent")) === (job.saved >= 1_000_000_000), "conversion threshold");
    if (["empty", "non-media", "skipped-media", "zero-bytes"].includes(scenario)) {
      check(!$(".scale-track") && !$(".protection-card") && !$(".top-panel"), "no empty charts or rankings");
      if (scenario !== "zero-bytes") check($(".dashboard-empty"), "explains absence of eligible media");
      if (job.processed === 0) check(!$(".result-math"), "no repeated empty totals");
      return;
    }
    check(Boolean($(".protection-card")) === (job.kept > 0), "protection card only for kept files");
    if (scenario === "mixed" || scenario === "hundred") await checkMenu();
    if (scenario === "legacy") {
      check(all(".media-rate").every(el => el.textContent.includes("未记录")), "legacy timing");
      $(".reveal-file").click(); await tick();
      check(calls.some(([cmd, args]) => cmd === "reveal_output" && args.index === 0), "in-place row action");
      return;
    }
    if (scenario !== "mixed") return;
    check(rect(".dashboard").height <= 300 && rect(".file-viewport tbody tr").bottom < innerHeight, "expanded bento and first file fit default window");
    const left = rect(".media-card"), right = rect(".protection-card");
    check(Math.abs(left.top - right.top) < 1 && right.left > left.right, "two middle cards in one row");
    check(all(".leader").every(el => Math.abs(el.getBoundingClientRect().top - rect(".leader").top) < 1), "single horizontal Top 5 row");
    const expectedCounts = [count, ...["compressed", "kept", "skipped"].map(s => byStatus(s).length)];
    check(all(".segments b").every((el, i) => +el.textContent === expectedCounts[i]), "status counts");
    const viewport = $(".file-viewport");
    viewport.scrollTop = 120;
    toggle.click(); await tick(); toggle.click(); await tick();
    check(titleStable() && Math.abs(viewport.scrollTop - 120) < 1, "disclosure preserves file list reading position");
    while (entries().length < count) {
      const n = entries().length;
      viewport.scrollTop = viewport.scrollHeight;
      viewport.dispatchEvent(new Event("scroll")); await tick();
      check(entries().length === Math.min(n + 80, count), "incremental append");
    }
    for (const [order, comparator] of [
      ["savings", (a, b) => saved(b) - saved(a)],
      ["ratio", (a, b) => saved(b)/b.before - saved(a)/a.before],
      ["size", (a, b) => b.before - a.before],
      ["status", (a, b) => ["skipped", "kept", "compressed"].indexOf(a.status) - ["skipped", "kept", "compressed"].indexOf(b.status)],
      ["scan", () => 0],
    ]) {
      await chooseSort(order);
      const ordered = [...rows].sort((a, b) => comparator(a, b) || a.index - b.index);
      check(entries().length === 80 && viewport.scrollTop === 0 && entries().every((f, i) => f === ordered[i].file), order + " sort and reset");
    }
    await pill(2);
    checkToolbar();
    check(all(".reason-tag").length === 4, "only triggered kept reasons");
    const reason = all(".reason-tag").find(el => el.textContent.includes("低码率"));
    check(+reason.querySelector("b").textContent === rows.filter(r => r.reason === "lowRate").length, "reason count");
    reason.click(); await tick();
    check(entries().every(f => f.includes("lowRate")), "reason filter");
    await change("input[type=search]", "002-LOWRATE", "input");
    check(entries().length === 1 && entries()[0] === rows[2].file, "combined live search");
    $(".diagnostics summary").click(); check($(".diagnostics").open, "diagnostics expand");
    reason.click(); await tick(); check(reason.getAttribute("aria-pressed") === "false", "reason toggles off");
    await pill(3);
    check(!entries().length && $(".empty") && all(".reason-tag").length === 2, "skipped reasons and empty search");
    await change("input[type=search]", "", "input");
    all(".reason-tag").find(el => el.textContent.includes("损坏")).click(); await tick();
    check(entries().every(f => f.includes("damaged")), "skipped reason filter");
    const tracks = all(".scale-track");
    const groupRows = {
      compressedVideo: rows.filter(r => r.mediaKind === "video" && r.status === "compressed"),
      compressedImage: rows.filter(r => r.mediaKind === "image" && r.status === "compressed"),
      keptMedia: byStatus("kept"), other: byStatus("skipped"),
    };
    for (const [key, group] of Object.entries(groupRows)) {
      $('.legend button i[data-bucket="' + key + '"]').parentElement.click(); await tick();
      check(entries().length && entries().every(f => group.some(r => r.file === f)), key + " clickable legend filters files");
      check(Boolean($(".reason-filters")) === ["kept","skipped"].includes(group[0].status), "secondary filters only for kept and skipped categories");
      $(".category-tag").click(); await tick();
      check(!$(".category-tag") && !$(".reason-filters"), "clearing category restores all files");
      for (const [n, field] of ["before", "after"].entries()) {
        const segment = tracks[n].querySelector('[data-bucket="' + key + '"]');
        const delta = Math.abs(segment.getBoundingClientRect().width - tracks[n].clientWidth * sum(group, field) / job.processed);
        check(delta < 1, key + " shared scale");
        // No key window is created for this test. Deliver the same DOM events WebKit emits in one.
        segment.dispatchEvent(n ? new FocusEvent("focus") : new MouseEvent("mouseenter")); await tick();
        check($('[role="tooltip"]')?.textContent.includes(String(group.length)) &&
          segment.getAttribute("aria-describedby") === "report-space-tip", key + " tooltip on " + field);
        segment.click(); await tick();
        check(entries().length > 0 && entries().every(f => group.some(r => r.file === f)), key + " chart drilldown");
        check($(".segments button[aria-pressed=true] i")?.className === group[0].status, key + " linked status pill");
        check($("#file-details-title small").textContent.trim() === group.length + " / " + count, "full drilldown count");
      }
    }
    const expectedFreed = tracks[1].clientWidth * job.saved / job.processed;
    check(Math.abs($(".freed").getBoundingClientRect().width - expectedFreed) < 1, "freed region on shared scale");
    const list = rows.filter(r => saved(r) > 0).sort((a, b) => saved(b)-saved(a) || a.index-b.index).slice(0, 5);
    check(all(".leader-name").every((el, n) => el.textContent === list[n].file.split("/").pop() && el.parentElement.title.includes(list[n].file)) &&
      all(".leader-name").length === 5, "top five pills show filenames and expose full paths");
    check(all(".protection-legend small").reduce((acc, el) => acc + Number(el.textContent.replace(/[()]/g, "")), 0) === job.kept, "protection coverage");
    const imageCount = rows.filter(r => r.mediaKind === "image" && r.status !== "skipped").length;
    const activeSeconds = new Set(rows.filter(r => r.mediaKind === "image" && r.status !== "skipped").map(r => r.processing.startedMs)).size;
    check($(".media-rate").textContent === (imageCount / activeSeconds).toLocaleString(undefined, { maximumFractionDigits: 2 }) + " 张/秒", "overlapping processing intervals");
    $(".leader").click(); await wait(() => $("dialog.comparison[open]"));
    check(calls.some(([cmd, args]) => cmd === "open_review" && args.index === list[0].index), "top saver opens its comparison");
    $(".close-review").click(); await wait(() => !$("dialog.comparison"));
    await pill(1);
    $(".reveal-file").click(); await tick();
    check(calls.some(([cmd, args]) => cmd === "reveal_output" && args.index === 0), "mirror row action including index zero");
    $(".row-action:not(.reveal-file)").click(); await wait(() => $("dialog.comparison[open]"));
    $(".close-review").click(); await wait(() => !$("dialog.comparison"));
    all(".report-actions button").find(el => el.textContent.includes("画质抽检")).click(); await wait(() => $("dialog.comparison[open]"));
    $(".close-review").click(); await wait(() => !$("dialog.comparison"));
    $(".dashboard-toggle").click(); await tick(); check(!$(".dashboard"), "dashboard collapses again");
  }
  addEventListener("DOMContentLoaded", () => run().then(
    () => window.webkit.messageHandlers.tested.postMessage("PASS " + scenario + " · " + count + " rows"),
    e => window.webkit.messageHandlers.tested.postMessage(String(e) + "\n" + e.stack),
  ));
})();
