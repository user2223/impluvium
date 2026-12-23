<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <div class="flex min-h-screen flex-1 bg-zinc-900">
    <div
      class="flex flex-1 flex-col justify-center px-4 py-12 sm:px-6 lg:flex-none lg:px-20 xl:px-24"
    >
      <div class="mx-auto w-full max-w-sm lg:w-96">
        <DropWordmark />
        <h1
          class="mt-8 text-2xl font-bold font-display leading-9 tracking-tight text-zinc-100"
        >
          {{ $t("setup.title") }}
        </h1>
        <SelectorLanguageListbox :show-text="false" class="mt-4 max-w-sm" />
        <p v-if="!code" class="mt-6 text-sm leading-6 text-zinc-400">
          {{ $t("setup.missingCode") }}
        </p>
        <form v-else class="mt-6 space-y-6" @submit.prevent="create">
          <p class="text-sm leading-6 text-zinc-400">
            {{ $t("setup.description") }} {{ $t("setup.rules") }}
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
              required
              class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 shadow-sm bg-zinc-950/20 text-zinc-300 ring-1 ring-inset ring-zinc-800 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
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
      </div>
    </div>
    <div class="relative hidden w-0 flex-1 lg:block">
      <img
        src="/wallpapers/signin.jpg"
        class="absolute inset-0 h-full w-full object-cover"
        alt=""
      />
    </div>
  </div>
</template>

<script setup lang="ts">
import type { SetupRequest } from "~/shared/api/shapes/SetupRequest";
import { readFailure } from "~/shared/api/error";
import { throwAccountLoadError } from "~/utils/account-load-error";

definePageMeta({
  layout: false,
});

const { t } = useI18n();
const router = useRouter();

useHead({
  title: t("setup.title"),
});

// The code comes after the "#", so the browser never sends it by itself. It
// leaves the address bar before anything else happens.
const code = new URLSearchParams(useRoute().hash.slice(1)).get("code") ?? "";
await router.replace({ path: "/setup", hash: "" });

const { body: auth } = await $registryFetch("GET /api/v1/auth").catch(
  throwAccountLoadError,
);
if (!auth.setupRequired) {
  await navigateTo("/auth/signin", { replace: true });
}

type Field = Exclude<keyof SetupRequest, "code">;
const account = reactive<Record<Field, string>>({
  username: "",
  displayName: "",
  email: "",
  password: "",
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
const signinError = useSigninError();

async function create() {
  if (loading.value) return;
  error.value = undefined;
  // There is no other administrator yet who could help after a typing mistake.
  if (account.password !== repeated.value) {
    error.value = t("setup.differentPasswords");
    return;
  }
  loading.value = true;
  try {
    await $registryFetch("POST /api/v1/setup", { body: { code, ...account } });
    await completeSignin();
  } catch (failure) {
    const reading = readFailure(failure);
    const invalid = reading?.kind === "api" ? reading.error.fields : undefined;
    if (reading?.kind === "api" && reading.error.code === "setup_finished") {
      await navigateTo("/auth/signin", { replace: true });
    } else if (invalid) {
      const names = fields.value
        .filter(({ name }) => invalid.some(({ field }) => field === name))
        .map(({ label }) => label);
      error.value = t("setup.invalid", { fields: names.join(", ") });
    } else {
      error.value = await signinError(failure);
    }
  } finally {
    loading.value = false;
  }
}
</script>
