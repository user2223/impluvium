<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <ModalTemplate v-model="open">
    <template #default>
      <DialogTitle as="h3" class="text-base font-semibold text-zinc-100">{{
        $t("users.admin.simple.inviteTitle")
      }}</DialogTitle>
      <p class="text-sm text-zinc-400">
        {{ $t("users.admin.simple.inviteDescription") }}
      </p>
      <form id="invitation" class="space-y-6" @submit.prevent="invite">
        <div>
          <label
            for="username"
            class="block text-sm font-medium leading-6 text-zinc-100"
            >{{ $t("users.admin.simple.inviteUsernameLabel") }}</label
          >
          <input
            id="username"
            v-model="username"
            name="invite-username"
            type="text"
            autocomplete="off"
            :placeholder="$t('users.admin.simple.inviteUsernamePlaceholder')"
            class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 bg-zinc-800 text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
          />
        </div>
        <div>
          <label
            for="email"
            class="block text-sm font-medium leading-6 text-zinc-100"
            >{{ $t("users.admin.simple.inviteEmailLabel") }}</label
          >
          <input
            id="email"
            v-model="email"
            name="invite-email"
            type="email"
            autocomplete="off"
            :placeholder="$t('users.admin.simple.inviteEmailPlaceholder')"
            class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 bg-zinc-800 text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
          />
        </div>
        <div>
          <label
            for="lifetime"
            class="block text-sm font-medium leading-6 text-zinc-100"
            >{{ $t("users.admin.simple.inviteExpiryLabel") }}</label
          >
          <select
            id="lifetime"
            v-model="days"
            name="lifetime"
            class="mt-2 block w-full rounded-md border-0 py-1.5 px-3 bg-zinc-800 text-zinc-100 shadow-sm ring-1 ring-inset ring-zinc-700 placeholder:text-zinc-400 focus:ring-2 focus:ring-inset focus:ring-blue-600 sm:text-sm sm:leading-6"
          >
            <option
              v-for="lifetime in lifetimes"
              :key="lifetime.days"
              :value="lifetime.days"
            >
              {{ lifetime.label }}
            </option>
          </select>
        </div>
        <label class="flex items-start gap-x-3 text-sm text-zinc-100">
          <input
            v-model="isAdmin"
            name="invite-admin"
            type="checkbox"
            class="mt-0.5 h-4 w-4 rounded bg-zinc-800 border-zinc-700 text-blue-600 focus:ring-blue-600"
          />
          <span>
            {{ $t("users.admin.simple.inviteAdminSwitchLabel") }}
            <span class="block text-zinc-400">{{
              $t("users.admin.simple.inviteAdminSwitchDescription")
            }}</span>
          </span>
        </label>
      </form>
      <p
        v-if="error"
        role="alert"
        class="rounded-md bg-red-600/10 p-4 text-sm font-medium text-red-600"
      >
        {{ error }}
      </p>
    </template>
    <template #buttons>
      <LoadingButton form="invitation" :loading="loading">{{
        $t("users.admin.simple.inviteButton")
      }}</LoadingButton>
      <button
        type="button"
        class="inline-flex items-center rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold text-zinc-100 ring-1 ring-inset ring-zinc-700 hover:bg-zinc-900"
        @click="open = false"
      >
        {{ $t("cancel") }}
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import { DialogTitle } from "@headlessui/vue";
import { failureText, readFailure } from "~/shared/api/error";
import type { NewInvitation } from "~/shared/api/shapes/NewInvitation";

const open = defineModel<boolean>({ required: true });
const emit = defineEmits<{ created: [invitation: NewInvitation] }>();

const { t } = useI18n();
const { signInAgain } = useRecentSignin();

const lifetimes = computed(() => [
  { days: 3, label: t("users.admin.simple.invite3Days") },
  { days: 7, label: t("users.admin.simple.inviteWeek") },
  { days: 30, label: t("users.admin.simple.inviteMonth") },
  { days: 182, label: t("users.admin.simple.invite6Months") },
  { days: 365, label: t("users.admin.simple.inviteYear") },
]);

const username = ref("");
const email = ref("");
const days = ref(3);
const isAdmin = ref(false);
const loading = ref(false);
const error = ref<string>();

// Nobody should make another administrator because of a tick from last time.
watch(open, () => {
  username.value = "";
  email.value = "";
  days.value = 3;
  isAdmin.value = false;
  error.value = undefined;
});

function explain(failure: unknown) {
  const reading = readFailure(failure);
  const invalid = reading?.kind === "api" ? reading.error.fields : undefined;
  if (invalid?.some(({ field }) => field === "username")) {
    return t("users.admin.simple.inviteUsernameFormat");
  }
  if (invalid?.some(({ field }) => field === "email")) {
    return t("users.admin.simple.inviteEmailDescription");
  }
  return failureText(failure, t("errors.unknown"));
}

async function invite() {
  if (loading.value) return;
  loading.value = true;
  error.value = undefined;
  try {
    const { body } = await $registryFetch(
      "POST /api/v1/admin/auth/invitation",
      {
        body: {
          ...(username.value && { username: username.value }),
          ...(email.value && { email: email.value }),
          isAdmin: isAdmin.value,
          expires: new Date(Date.now() + days.value * 86_400_000).toISOString(),
        },
        timeout: 15000,
      },
    );
    emit("created", body);
    open.value = false;
  } catch (failure) {
    const reading = readFailure(failure);
    if (reading?.kind === "api" && reading.error.code === "forbidden") {
      // The last sign-in got too old while the dialog was open.
      await signInAgain();
      return;
    }
    error.value = explain(failure);
  } finally {
    loading.value = false;
  }
}
</script>
