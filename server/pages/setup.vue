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
        <AuthAccountForm v-else :create="create">{{
          $t("setup.description")
        }}</AuthAccountForm>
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

useHead({
  title: t("setup.title"),
});

const code = await takeCode();

const { body: auth } = await $registryFetch("GET /api/v1/auth").catch(
  throwAccountLoadError,
);
if (!auth.setupRequired) {
  await navigateTo("/auth/signin", { replace: true });
}

async function create(account: Omit<SetupRequest, "code">) {
  try {
    await $registryFetch("POST /api/v1/setup", { body: { code, ...account } });
  } catch (failure) {
    const reading = readFailure(failure);
    if (reading?.kind === "api" && reading.error.code === "setup_finished") {
      await navigateTo("/auth/signin", { replace: true });
      return;
    }
    throw failure;
  }
  await completeSignin();
}
</script>
