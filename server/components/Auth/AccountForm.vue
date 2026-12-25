<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <form class="mt-6 space-y-6" @submit.prevent="submit">
    <p class="text-sm leading-6 text-zinc-400">
      <slot /> {{ $t("setup.rules") }}
    </p>
    <div v-for="field in fields" :key="field.name">
      <label
        :for="field.name"
        class="block text-sm font-medium leading-6 text-zinc-300"
        >{{ field.label }}</label
      >
      <input
        :id="field.name"
        v-model="account[field.name]"
        :name="field.name"
        :type="field.type"
        :autocomplete="field.autocomplete"
        :readonly="field.name in fixed"
        required
        class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 shadow-sm bg-zinc-950/20 text-zinc-300 ring-1 ring-inset ring-zinc-800 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6 read-only:text-zinc-500"
      />
    </div>
    <div>
      <label
        for="repeated"
        class="block text-sm font-medium leading-6 text-zinc-300"
        >{{ $t("setup.repeatPassword") }}</label
      >
      <input
        id="repeated"
        v-model="repeated"
        name="repeated"
        type="password"
        autocomplete="new-password"
        required
        class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 shadow-sm bg-zinc-950/20 text-zinc-300 ring-1 ring-inset ring-zinc-800 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
      />
    </div>
    <LoadingButton class="w-full" :loading="loading">{{
      $t("setup.submit")
    }}</LoadingButton>
    <p
      v-if="error"
      role="alert"
      class="rounded-md bg-red-600/10 p-4 text-sm font-medium text-red-600"
    >
      {{ error }}
    </p>
  </form>
</template>

<script setup lang="ts">
import { readFailure } from "~/shared/api/error";

type Field = "username" | "displayName" | "email" | "password";

const {
  create,
  explain = () => undefined,
  fixed = {},
} = defineProps<{
  /** Creates the account. What it throws becomes the text of the form. */
  create: (account: Record<Field, string>) => Promise<void>;
  /** The text for a failure that the page knows better than the form. */
  explain?: (failure: unknown) => string | undefined;
  /** What somebody else has decided. */
  fixed?: Partial<Record<Field, string>>;
}>();

const { t } = useI18n();
const signinError = useSigninError();

const account = reactive<Record<Field, string>>({
  username: "",
  displayName: "",
  email: "",
  password: "",
  ...fixed,
});
const repeated = ref("");
const fields = computed<
  { name: Field; label: string; type: string; autocomplete: string }[]
>(() => [
  {
    name: "username",
    label: t("auth.username"),
    type: "text",
    autocomplete: "username",
  },
  {
    name: "displayName",
    label: t("setup.displayName"),
    type: "text",
    autocomplete: "name",
  },
  {
    name: "email",
    label: t("setup.email"),
    type: "email",
    autocomplete: "email",
  },
  {
    name: "password",
    label: t("auth.password"),
    type: "password",
    autocomplete: "new-password",
  },
]);

const loading = ref(false);
const error = ref<string>();

async function submit() {
  if (loading.value) return;
  error.value = undefined;
  // Nobody could sign in after a typing mistake.
  if (account.password !== repeated.value) {
    error.value = t("setup.differentPasswords");
    return;
  }
  loading.value = true;
  try {
    await create({ ...account });
  } catch (failure) {
    const reading = readFailure(failure);
    const invalid = reading?.kind === "api" ? reading.error.fields : undefined;
    if (invalid) {
      const names = fields.value
        .filter(({ name }) => invalid.some(({ field }) => field === name))
        .map(({ label }) => label);
      error.value = t("setup.invalid", { fields: names.join(", ") });
    } else {
      error.value = explain(failure) ?? (await signinError(failure));
    }
  } finally {
    loading.value = false;
  }
}
</script>
