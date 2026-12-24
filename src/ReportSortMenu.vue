<script setup lang="ts">
import { nextTick, ref, watch } from "vue";
import { Check, ChevronDown, ListFilter } from "@lucide/vue";
import { sortNames, type Sort } from "./report";
import { t } from "./text";

const sort = defineModel<Sort>({ required: true });
const open = ref(false);
const trigger = ref<HTMLButtonElement>();
const menu = ref<HTMLElement>();
const position = ref({ top: "0px", left: "0px", maxHeight: "none" });
const keys = Object.keys(sortNames) as Sort[];
const menuLabel = t("文件排序", "Sort files");

function place() {
  if (!trigger.value || !menu.value) return;
  const anchor = trigger.value.getBoundingClientRect();
  const box = menu.value;
  const gap = 5, edge = 8;
  const above = anchor.top - gap - edge;
  const below = window.innerHeight - anchor.bottom - gap - edge;
  const height = box.scrollHeight + box.offsetHeight - box.clientHeight;
  const up = below < height && above > below;
  const room = Math.max(0, up ? above : below);
  position.value = {
    top: (up ? anchor.top - gap - Math.min(height, room) : anchor.bottom + gap) + "px",
    left: Math.max(edge, Math.min(anchor.right, document.documentElement.clientWidth - edge) - box.offsetWidth) + "px",
    maxHeight: room + "px",
  };
}
function options() {
  return Array.from(menu.value?.querySelectorAll<HTMLButtonElement>('[role="menuitemradio"]') ?? []);
}
async function show() {
  open.value = true;
  await nextTick();
  if (!open.value) return;
  place();
  options()[keys.indexOf(sort.value)]?.focus({ preventScroll: true });
}
function close(restoreFocus = false) {
  open.value = false;
  if (restoreFocus) trigger.value?.focus({ preventScroll: true });
}
function choose(key: Sort) {
  sort.value = key;
  close(true);
}
function navigate(event: KeyboardEvent) {
  if (event.key === "Escape") {
    event.preventDefault();
    close(true);
    return;
  }
  if (event.key === "Tab") {
    // Let the browser tab onwards from the trigger in the toolbar's natural order.
    close(true);
    return;
  }
  const items = options();
  const current = items.indexOf(event.target as HTMLButtonElement);
  if (event.key === "Enter" || event.key === " ") {
    event.preventDefault();
    if (current >= 0) choose(keys[current]!);
    return;
  }
  let index: number;
  switch (event.key) {
    case "ArrowDown": index = (current + 1) % items.length; break;
    case "ArrowUp": index = (current - 1 + items.length) % items.length; break;
    case "Home": index = 0; break;
    case "End": index = items.length - 1; break;
    default: return;
  }
  event.preventDefault();
  items[index]?.focus({ preventScroll: true });
}
watch(open, (shown, _, onCleanup) => {
  if (!shown) return;
  const outside = (event: Event) => {
    const target = event.target as Node;
    if (!trigger.value?.contains(target) && !menu.value?.contains(target)) close();
  };
  document.addEventListener("pointerdown", outside, true);
  document.addEventListener("focusin", outside);
  window.addEventListener("resize", place);
  window.addEventListener("scroll", place, true);
  onCleanup(() => {
    document.removeEventListener("pointerdown", outside, true);
    document.removeEventListener("focusin", outside);
    window.removeEventListener("resize", place);
    window.removeEventListener("scroll", place, true);
  });
});
</script>

<template>
  <button ref="trigger" type="button" class="sort-trigger" aria-haspopup="menu"
    :aria-expanded="open" :aria-controls="open ? 'file-sort-menu' : undefined"
    :aria-label="menuLabel + ' · ' + sortNames[sort]" :title="menuLabel + ' · ' + sortNames[sort]"
    @click="open ? close() : show()" @keydown.down.prevent="show" @keydown.up.prevent="show">
    <ListFilter :size="14" /><span>{{ sortNames[sort] }}</span><ChevronDown :size="11" />
  </button>
  <Teleport to="body">
    <div v-if="open" id="file-sort-menu" ref="menu" class="sort-popup" role="menu"
      :aria-label="menuLabel" :style="position" @keydown="navigate">
      <button v-for="key in keys" :key="key" type="button" role="menuitemradio" tabindex="-1"
        :aria-checked="sort === key" @click="choose(key)">
        {{ sortNames[key] }}<Check v-if="sort === key" :size="15" :stroke-width="2.3" />
      </button>
    </div>
  </Teleport>
</template>

<style scoped>
.sort-trigger {
  display: inline-flex; align-items: center; justify-content: center; gap: 5px;
  flex: none; height: 29px; max-width: 132px; padding: 0 8px;
  border: 1px solid var(--line); border-radius: 8px; background: #fff;
  color: var(--ink); font-size: 12px; white-space: nowrap;
}
.sort-trigger svg { flex: none; color: var(--muted); }
.sort-trigger span { overflow: hidden; text-overflow: ellipsis; }
.sort-trigger:hover, .sort-trigger[aria-expanded="true"] { background: var(--pale); border-color: #b5c9b8; }
.sort-trigger:focus-visible { outline: none; box-shadow: 0 0 0 2px #42745666; }
.sort-popup {
  position: fixed; z-index: 10; width: max-content; min-width: 182px; max-width: calc(100vw - 16px);
  overflow-y: auto; padding: 4px; background: #fff; border: 1px solid var(--line); border-radius: 10px;
  box-shadow: 0 5px 18px #203b2d1a, 0 1px 4px #203b2d0d; font-size: 12px;
}
.sort-popup button {
  display: flex; align-items: center; justify-content: space-between; gap: 16px;
  width: 100%; min-height: 29px; padding: 4px 9px; border-radius: 6px; text-align: left;
}
.sort-popup button:hover, .sort-popup button:focus-visible { outline: none; background: #eff4ed; }
.sort-popup button[aria-checked="true"] { color: var(--green); font-weight: 620; }
@media (max-width: 800px) {
  .sort-trigger { width: 33px; gap: 1px; padding: 0; }
  .sort-trigger span { display: none; }
}
</style>
