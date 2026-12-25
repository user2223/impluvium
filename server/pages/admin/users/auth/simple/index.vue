<!-- SPDX-FileCopyrightText: 2026 the impluvium contributors -->
<!-- SPDX-License-Identifier: AGPL-3.0-only -->

<template>
  <div>
    <div class="mx-auto max-w-2xl lg:mx-0">
      <h2
        class="mt-2 text-xl font-semibold tracking-tight text-zinc-100 sm:text-3xl"
      >
        {{ $t("users.admin.simple.title") }}
      </h2>
      <p
        class="mt-2 text-pretty text-sm font-medium text-zinc-400 sm:text-md/8"
      >
        {{ $t("users.admin.simple.description") }}
      </p>
    </div>

    <div
      class="flex flex-wrap items-center justify-between gap-4 border-b border-zinc-700 py-5"
    >
      <h3 class="text-base font-semibold text-zinc-100">
        {{ $t("users.admin.simple.invitationTitle") }}
      </h3>
      <LoadingButton type="button" :loading="checking" @click="startInvitation">
        {{ $t("users.admin.simple.createInvitation") }}
      </LoadingButton>
    </div>
    <p v-if="error" role="alert" class="py-4 text-sm text-red-600">
      {{ error }}
    </p>
    <OneTimeLink
      v-if="latest"
      :key="latest.invitation.id"
      :link="latest.link"
      class="mt-5"
      @done="latest = undefined"
    >
      {{ $t("users.admin.simple.linkReady") }}
    </OneTimeLink>

    <ul role="list" class="divide-y divide-zinc-800">
      <li
        v-for="invitation in invitations"
        :key="invitation.id"
        class="flex justify-between gap-x-6 py-5"
      >
        <div class="min-w-0 flex-auto">
          <p class="text-sm/6 font-semibold text-zinc-100">
            {{ title(invitation) }}
          </p>
          <p
            v-if="invitation.kind === 'invitation'"
            class="mt-1 text-xs/5 text-zinc-500"
          >
            {{
              invitation.username ?? $t("users.admin.simple.noUsernameEnforced")
            }}
            {{ $t("common.divider") }}
            {{ invitation.email ?? $t("users.admin.simple.noEmailEnforced") }}
          </p>
        </div>
        <div class="flex shrink-0 items-center gap-x-4 text-sm text-zinc-500">
          <div class="text-right">
            <p>
              <i18n-t
                keypath="users.admin.simple.created"
                tag="span"
                scope="global"
              >
                <template #time>
                  <RelativeTime :date="invitation.created" />
                </template>
              </i18n-t>
            </p>
            <p>
              <i18n-t
                keypath="users.admin.simple.expires"
                tag="span"
                scope="global"
              >
                <template #expiry>
                  <RelativeTime :date="invitation.expires" />
                </template>
              </i18n-t>
            </p>
          </div>
          <button
            type="button"
            :aria-label="$t('common.delete')"
            @click="() => remove(invitation.id)"
          >
            <TrashIcon class="h-5 w-5 text-red-600" aria-hidden="true" />
          </button>
        </div>
      </li>
    </ul>
    <p v-if="invitations.length === 0" class="py-4 text-zinc-400 text-sm">
      {{ $t("users.admin.simple.noInvitations") }}
    </p>

    <ModalCreateInvitation v-model="isInviting" @created="show" />
  </div>
</template>

<script setup lang="ts">
import { TrashIcon } from "@heroicons/vue/24/solid";
import { failureStatus, failureText } from "~/shared/api/error";
import type { Invitation } from "~/shared/api/shapes/Invitation";
import type { NewInvitation } from "~/shared/api/shapes/NewInvitation";
import { throwAccountLoadError } from "~/utils/account-load-error";

const { t } = useI18n();
const { check } = useRecentSignin();

definePageMeta({
  layout: "admin",
});

useHead({
  title: "Simple authentication",
});

const { body } = await $registryFetch(
  "GET /api/v1/admin/auth/invitation",
).catch(throwAccountLoadError);
const invitations = ref(body);

function title({ kind, isAdmin, username }: Invitation) {
  if (kind === "password") {
    return t("users.admin.simple.passwordLink", { username });
  }
  return isAdmin
    ? t("users.admin.simple.adminInvitation")
    : t("users.admin.simple.userInvitation");
}

const latest = ref<NewInvitation>();
const error = ref<string>();
const isInviting = ref(false);
const checking = ref(false);

async function startInvitation() {
  if (checking.value) return;
  checking.value = true;
  error.value = undefined;
  try {
    // Before anybody fills in the form.
    isInviting.value = await check();
  } catch (failure) {
    error.value = failureText(failure, t("errors.unknown"));
  } finally {
    checking.value = false;
  }
}

function show(created: NewInvitation) {
  latest.value = created;
  invitations.value.unshift(created.invitation);
}

async function remove(id: string) {
  error.value = undefined;
  try {
    await $registryFetch("DELETE /api/v1/admin/auth/invitation", {
      body: { id },
    });
  } catch (failure) {
    // Used, expired or removed already.
    if (failureStatus(failure) !== 404) {
      error.value = failureText(failure, t("errors.unknown"));
      return;
    }
  }
  invitations.value = invitations.value.filter((entry) => entry.id !== id);
  if (latest.value?.invitation.id === id) latest.value = undefined;
}
</script>
