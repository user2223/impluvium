<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <form class="max-w-sm space-y-6" @submit.prevent="submit">
    <div>
      <h3 class="text-base font-semibold text-zinc-100">
        {{ $t("account.password.title") }}
      </h3>
      <p class="mt-1 text-sm leading-6 text-zinc-400">
        {{ $t("account.password.description") }}
      </p>
    </div>
    <!-- Tells password managers which entry to update. -->
    <input
      type="text"
      name="username"
      autocomplete="username"
      :value="username"
      readonly
      hidden
    />
    <div v-for="field in fields" :key="field.name">
      <label
        :for="field.name"
        class="block text-sm font-medium leading-6 text-zinc-300"
        >{{ field.label }}</label
      >
      <input
        :id="field.name"
        v-model="passwords[field.name]"
        :name="field.name"
        type="password"
        :autocomplete="field.autocomplete"
        required
        class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 shadow-sm bg-zinc-950/20 text-zinc-300 ring-1 ring-inset ring-zinc-800 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
      />
    </div>
    <LoadingButton :loading="loading">{{
      $t("account.password.submit")
    }}</LoadingButton>
    <p
      v-if="result"
      role="alert"
      class="rounded-md p-4 text-sm font-medium"
      :class="
        result.changed
          ? 'bg-green-600/10 text-green-500'
          : 'bg-red-600/10 text-red-600'
      "
    >
      {{ result.text }}
    </p>
  </form>
</template>

<script setup lang="ts">
defineProps<{ username: string }>();

const { t } = useI18n();
const changePassword = usePasswordChange();

const passwords = reactive({ current: "", new: "", repeated: "" });
const fields = computed<
  { name: keyof typeof passwords; label: string; autocomplete: string }[]
>(() => [
  {
    name: "current",
    label: t("account.password.current"),
    autocomplete: "current-password",
  },
  {
    name: "new",
    label: t("account.password.new"),
    autocomplete: "new-password",
  },
  {
    name: "repeated",
    label: t("account.password.repeat"),
    autocomplete: "new-password",
  },
]);

const loading = ref(false);
const result = ref<{ changed: boolean; text: string }>();

async function submit() {
  if (loading.value) return;
  result.value = undefined;
  if (passwords.new !== passwords.repeated) {
    result.value = { changed: false, text: t("setup.differentPasswords") };
    return;
  }
  loading.value = true;
  result.value = await changePassword(passwords.current, passwords.new);
  loading.value = false;
  if (result.value.changed) {
    Object.assign(passwords, { current: "", new: "", repeated: "" });
  }
}
</script>
