<!-- eslint-disable vue/no-v-html -->
<template>
  <div class="flex flex-col gap-4">
    <div class="flex flex-wrap gap-2">
      <button
        v-for="shortcut in shortcuts"
        :key="shortcut.label"
        type="button"
        class="px-2 py-1 text-sm rounded bg-zinc-800 text-zinc-300 hover:bg-zinc-700 transition-colors"
        @click="() => apply(shortcut)"
      >
        {{ shortcut.label }}
      </button>
    </div>

    <div class="grid grid-rows-2 sm:grid-cols-2 sm:grid-rows-1 gap-4 h-[400px]">
      <div class="flex min-h-0 flex-col">
        <span class="text-sm text-zinc-500 mb-2">{{ $t("editor.text") }}</span>
        <textarea
          :id="id"
          ref="area"
          v-model="text"
          :required="required"
          :maxlength="maxlength"
          class="flex-1 rounded-md bg-zinc-900 border-zinc-700 text-zinc-100 shadow-sm focus:border-primary-500 focus:ring-primary-500 font-mono resize-none"
          @keydown.enter="(event) => continueList(event)"
        />
      </div>
      <div class="flex min-h-0 flex-col">
        <span class="text-sm text-zinc-500 mb-2">{{
          $t("editor.preview")
        }}</span>
        <div
          class="flex-1 p-4 rounded-md bg-zinc-900 border border-zinc-700 overflow-y-auto"
        >
          <div
            class="prose prose-invert prose-sm prose-a:text-blue-400 max-w-none break-words"
            v-html="preview"
          />
        </div>
      </div>
    </div>
    <p class="text-sm text-zinc-500">{{ $t("editor.guide") }}</p>
  </div>
</template>

<script setup lang="ts">
import { micromark } from "micromark";

defineProps<{ id: string; required?: boolean; maxlength?: number }>();
const text = defineModel<string>({ required: true });

const { t } = useI18n();
const area = ref<HTMLTextAreaElement>();

// By default micromark leaves out HTML and links that run a script.
const preview = computed(() => micromark(text.value));

const shortcuts = [
  {
    label: t("editor.bold"),
    prefix: "**",
    suffix: "**",
    placeholder: t("editor.boldPlaceholder"),
  },
  {
    label: t("editor.italic"),
    prefix: "_",
    suffix: "_",
    placeholder: t("editor.italicPlaceholder"),
  },
  {
    label: t("editor.link"),
    prefix: "[",
    suffix: "](url)",
    placeholder: t("editor.linkPlaceholder"),
  },
  {
    label: t("editor.code"),
    prefix: "`",
    suffix: "`",
    placeholder: t("editor.codePlaceholder"),
  },
  {
    label: t("editor.listItem"),
    prefix: "- ",
    suffix: "",
    placeholder: t("editor.listItemPlaceholder"),
  },
  {
    label: t("editor.heading"),
    prefix: "## ",
    suffix: "",
    placeholder: t("editor.headingPlaceholder"),
  },
];

/** Selects a part of the text as soon as the field shows the new one. */
function select(from: number, to = from) {
  void nextTick(() => {
    area.value?.focus();
    area.value?.setSelectionRange(from, to);
  });
}

/** A new line in a list begins the next item. */
function continueList(event: KeyboardEvent) {
  if (!area.value || event.isComposing) return;
  const { selectionStart: start, selectionEnd: end } = area.value;
  const before = text.value.slice(0, start);
  const line = before.slice(before.lastIndexOf("\n") + 1);
  const item = line.match(/^(\s*)([-*+]|\d+\.)\s/);
  if (!item) return;
  event.preventDefault();
  if (line.trim() === item[0].trim()) {
    // An item without a text ends the list.
    text.value = before.slice(0, start - line.length) + text.value.slice(end);
    select(start - line.length);
    return;
  }
  const added = `\n${item[1]}${item[2]} `;
  text.value = before + added + text.value.slice(end);
  select(start + added.length);
}

function apply({ prefix, suffix, placeholder }: (typeof shortcuts)[number]) {
  if (!area.value) return;
  const { selectionStart: start, selectionEnd: end } = area.value;
  const chosen = text.value.slice(start, end) || placeholder;
  text.value =
    text.value.slice(0, start) +
    prefix +
    chosen +
    suffix +
    text.value.slice(end);
  const from = start + prefix.length;
  select(from, from + chosen.length);
}
</script>
