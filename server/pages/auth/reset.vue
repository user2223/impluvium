<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <div class="flex min-h-screen flex-1 bg-zinc-900">
    <div
      class="flex flex-1 flex-col justify-center px-4 py-12 sm:px-6 lg:flex-none lg:px-20 xl:px-24"
    >
      <div class="mx-auto w-full max-w-sm lg:w-96">
        <ApplicationLogo class="h-10 w-auto" />
        <h1
          class="mt-8 text-2xl font-bold font-display leading-9 tracking-tight text-zinc-100"
        >
          {{ $t("auth.reset.title") }}
        </h1>
        <SelectorLanguageListbox :show-text="false" class="mt-4 max-w-sm" />
        <form v-if="link" class="mt-6 space-y-6" @submit.prevent="submit">
          <p class="text-sm leading-6 text-zinc-400">
            {{ $t("auth.reset.description", { username: link.username }) }}
          </p>
          <!-- Tells password managers which entry to update. -->
          <input
            type="text"
            name="username"
            autocomplete="username"
            :value="link.username"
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
              autocomplete="new-password"
              required
              class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 shadow-sm bg-zinc-950/20 text-zinc-300 ring-1 ring-inset ring-zinc-800 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
            />
          </div>
          <LoadingButton class="w-full" :loading="loading">{{
            $t("auth.reset.submit")
          }}</LoadingButton>
          <p
            v-if="error"
            role="alert"
            class="rounded-md bg-red-600/10 p-4 text-sm font-medium text-red-600"
          >
            {{ error }}
          </p>
        </form>
        <AuthLinkProblem v-else :problem="problem" :retry="canRetry && open" />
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
import { readFailure } from "~/shared/api/error";

definePageMeta({
  layout: false,
});

const { t } = useI18n();
const router = useRouter();
const signinName = useSigninName();
const signinError = useSigninError();

useHead({
  title: t("auth.reset.title"),
});

const code = await takeCode();
const { link, problem, canRetry, open } = useOneTimeLink(code, "password");
await open();

const passwords = reactive({ password: "", repeated: "" });
const fields = computed<{ name: keyof typeof passwords; label: string }[]>(
  () => [
    { name: "password", label: t("account.password.new") },
    { name: "repeated", label: t("account.password.repeat") },
  ],
);
const loading = ref(false);
const error = ref<string>();

async function explain(failure: unknown) {
  if (isInvalidLink(failure)) return t("auth.link.invalid");
  const reading = readFailure(failure);
  return reading?.kind === "api" && reading.error.fields
    ? t("account.password.tooShort")
    : signinError(failure);
}

async function submit() {
  if (loading.value) return;
  error.value = undefined;
  if (passwords.password !== passwords.repeated) {
    error.value = t("setup.differentPasswords");
    return;
  }
  loading.value = true;
  try {
    await $registryFetch("POST /api/v1/auth/link/password", {
      body: { code, password: passwords.password },
      timeout: 15000,
    });
    signinName.value = link.value?.username ?? "";
    await router.push("/auth/signin");
  } catch (failure) {
    error.value = await explain(failure);
  } finally {
    loading.value = false;
  }
}
</script>
