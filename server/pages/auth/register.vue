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
          {{ $t("auth.register.title") }}
        </h1>
        <SelectorLanguageListbox :show-text="false" class="mt-4 max-w-sm" />
        <AuthAccountForm
          v-if="link"
          :create="create"
          :explain="explain"
          :fixed="fixed"
          >{{ $t("auth.register.subheader") }}</AuthAccountForm
        >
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
import type { RegistrationRequest } from "~/shared/api/shapes/RegistrationRequest";
import { readFailure } from "~/shared/api/error";

definePageMeta({
  layout: false,
});

const { t } = useI18n();
const router = useRouter();
const signinName = useSigninName();

useHead({
  title: t("auth.register.title"),
});

const code = await takeCode();
const { link, problem, canRetry, open } = useOneTimeLink(code, "invitation");
await open();

const fixed = computed(() => {
  const { username, email } = link.value ?? {};
  return { ...(username && { username }), ...(email && { email }) };
});

function explain(failure: unknown) {
  if (isInvalidLink(failure)) return t("auth.link.invalid");
  const reading = readFailure(failure);
  const isTaken =
    reading?.kind === "api" && reading.error.code === "username_taken";
  // Nobody can choose another name with this invitation.
  return isTaken && fixed.value.username
    ? t("auth.register.nameTaken")
    : undefined;
}

async function create(account: Omit<RegistrationRequest, "code">) {
  await $registryFetch("POST /api/v1/auth/link/account", {
    body: { code, ...account },
    timeout: 15000,
  });
  signinName.value = account.username;
  await router.push("/auth/signin");
}
</script>
