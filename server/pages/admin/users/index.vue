<template>
  <div>
    <div class="sm:flex sm:items-center">
      <div class="sm:flex-auto">
        <h1 class="text-base font-semibold text-zinc-100">
          {{ $t("header.admin.users") }}
        </h1>
        <p class="mt-2 text-sm text-zinc-400">
          {{ $t("users.admin.description") }}
        </p>
      </div>
      <div class="mt-4 sm:ml-16 sm:mt-0 sm:flex-none">
        <NuxtLink
          to="/admin/users/auth"
          class="block rounded-md bg-blue-600 px-3 py-2 text-center text-sm font-semibold text-white shadow-sm transition-all duration-200 hover:bg-blue-500 hover:scale-105 hover:shadow-lg active:scale-95 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
        >
          <i18n-t keypath="users.admin.authLink" tag="span" scope="global">
            <template #arrow>
              <span aria-hidden="true">{{ $t("chars.arrow") }}</span>
            </template>
          </i18n-t>
        </NuxtLink>
      </div>
    </div>

    <p v-if="problem" role="alert" class="mt-4 text-sm text-red-600">
      {{ problem }}
    </p>
    <OneTimeLink
      v-if="passwordLink"
      :key="passwordLink.link"
      :link="passwordLink.link"
      class="mt-5"
      @done="passwordLink = undefined"
    >
      {{
        $t("users.admin.passwordLinkReady", { username: passwordLink.username })
      }}
    </OneTimeLink>

    <!-- Users Table -->
    <div class="mt-8 flow-root">
      <div class="-mx-4 -my-2 overflow-x-auto sm:-mx-6 lg:-mx-8">
        <div class="inline-block min-w-full py-2 align-middle sm:px-6 lg:px-8">
          <div
            class="overflow-hidden rounded-lg border border-zinc-800 bg-zinc-900 shadow"
          >
            <table class="min-w-full divide-y divide-zinc-700">
              <thead>
                <tr class="bg-zinc-800/50">
                  <th
                    scope="col"
                    class="py-3.5 pl-4 pr-3 text-left text-sm font-semibold text-zinc-100 sm:pl-6"
                  >
                    {{ $t("users.admin.displayNameHeader") }}
                  </th>
                  <th
                    scope="col"
                    class="px-3 py-3.5 text-left text-sm font-semibold text-zinc-100"
                  >
                    {{ $t("users.admin.usernameHeader") }}
                  </th>
                  <th
                    scope="col"
                    class="px-3 py-3.5 text-left text-sm font-semibold text-zinc-100"
                  >
                    {{ $t("users.admin.emailHeader") }}
                  </th>
                  <th
                    scope="col"
                    class="px-3 py-3.5 text-left text-sm font-semibold text-zinc-100"
                  >
                    {{ $t("users.admin.adminHeader") }}
                  </th>
                  <th
                    scope="col"
                    class="px-3 py-3.5 text-left text-sm font-semibold text-zinc-100"
                  >
                    {{ $t("users.admin.authoptionsHeader") }}
                  </th>
                  <th scope="col" class="relative py-3.5 pl-3 pr-4 sm:pr-6">
                    <span class="sr-only">
                      {{ $t("users.admin.srEditLabel") }}
                    </span>
                  </th>
                </tr>
              </thead>
              <tbody class="divide-y divide-zinc-700">
                <tr
                  v-for="user in users"
                  :key="user.id"
                  class="hover:bg-zinc-800/50 transition-colors duration-150"
                >
                  <td
                    class="whitespace-nowrap py-4 pl-4 pr-3 text-sm font-medium text-zinc-100 sm:pl-6"
                  >
                    {{ user.displayName }}
                    <span
                      v-if="!user.enabled"
                      class="ml-2 inline-flex items-center rounded-md bg-red-400/10 px-2 py-1 text-xs font-medium text-red-400 ring-1 ring-inset ring-red-400/20"
                    >
                      {{ $t("users.admin.disabled") }}
                    </span>
                  </td>
                  <td class="whitespace-nowrap px-3 py-4 text-sm text-zinc-400">
                    {{ user.username }}
                  </td>
                  <td class="whitespace-nowrap px-3 py-4 text-sm text-zinc-400">
                    {{ user.email }}
                  </td>
                  <td class="whitespace-nowrap px-3 py-4 text-sm">
                    <span
                      :class="[
                        'inline-flex items-center rounded-md px-2 py-1 text-xs font-medium ring-1 ring-inset',
                        user.admin
                          ? 'bg-blue-400/10 text-blue-400 ring-blue-400/20'
                          : 'bg-zinc-400/10 text-zinc-400 ring-zinc-400/20',
                      ]"
                    >
                      {{
                        user.admin
                          ? $t("users.admin.adminUserLabel")
                          : $t("users.admin.normalUserLabel")
                      }}
                    </span>
                  </td>
                  <td class="whitespace-nowrap px-3 py-4 text-sm text-zinc-400">
                    <div class="flex flex-wrap gap-1">
                      <span
                        v-for="mec in user.authMecs"
                        :key="mec.mec"
                        class="inline-flex items-center rounded-md bg-zinc-400/10 px-2 py-1 text-xs font-medium text-zinc-400 ring-1 ring-inset ring-zinc-400/20"
                      >
                        {{ mec.mec }}
                      </span>
                    </div>
                  </td>
                  <td
                    class="relative whitespace-nowrap py-4 pl-3 pr-4 text-right text-sm font-medium sm:pr-6 space-x-2"
                  >
                    <template v-if="user.id !== currentUser?.id">
                      <button
                        type="button"
                        class="px-2 py-1 rounded bg-zinc-800 text-sm/6 font-semibold text-zinc-300 hover:text-zinc-100"
                        @click="
                          () =>
                            user.enabled ? makePasswordLink(user) : enable(user)
                        "
                      >
                        {{
                          user.enabled
                            ? $t("users.admin.passwordLink")
                            : $t("users.admin.enable")
                        }}
                      </button>
                      <button
                        type="button"
                        class="px-2 py-1 rounded bg-red-900/50 backdrop-blur-sm transition text-sm/6 font-semibold text-red-400 hover:text-red-100 inline-flex gap-x-2 items-center duration-200 hover:scale-105"
                        @click="
                          () =>
                            user.enabled
                              ? (userToDisable = user)
                              : (userToDelete = user)
                        "
                      >
                        {{
                          user.enabled
                            ? $t("users.admin.disable")
                            : $t("users.admin.delete")
                        }}
                      </button>
                    </template>
                  </td>
                </tr>
              </tbody>
            </table>
          </div>
        </div>
      </div>
    </div>
    <ModalDisableUser
      v-if="userToDisable"
      :key="userToDisable.id"
      :user="userToDisable"
      @close="userToDisable = undefined"
    />
    <ModalDeleteUser
      v-if="userToDelete"
      :key="userToDelete.id"
      :user="userToDelete"
      @close="userToDelete = undefined"
    />

    <!-- Groups Section -->
    <div v-if="groups" class="mt-12">
      <div class="sm:flex sm:items-center">
        <div class="sm:flex-auto">
          <h2 class="text-base font-semibold text-zinc-100">
            {{ $t("users.admin.groups.title") }}
          </h2>
          <p class="mt-2 text-sm text-zinc-400">
            {{ $t("users.admin.groups.description") }}
          </p>
        </div>
        <div class="mt-4 sm:ml-16 sm:mt-0 sm:flex-none">
          <button
            class="block rounded-md bg-blue-600 px-3 py-2 text-center text-sm font-semibold text-white shadow-sm transition-all duration-200 hover:bg-blue-500 hover:scale-105 hover:shadow-lg active:scale-95 focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-blue-600"
            @click="showCreateGroup = true"
          >
            {{ $t("users.admin.groups.createGroup") }}
          </button>
        </div>
      </div>

      <div class="mt-8 flow-root">
        <div class="-mx-4 -my-2 overflow-x-auto sm:-mx-6 lg:-mx-8">
          <div
            class="inline-block min-w-full py-2 align-middle sm:px-6 lg:px-8"
          >
            <div
              class="overflow-hidden rounded-lg border border-zinc-800 bg-zinc-900 shadow"
            >
              <table class="min-w-full divide-y divide-zinc-700">
                <thead>
                  <tr class="bg-zinc-800/50">
                    <th
                      scope="col"
                      class="py-3.5 pl-4 pr-3 text-left text-sm font-semibold text-zinc-100 sm:pl-6"
                    >
                      {{ $t("users.admin.groups.name") }}
                    </th>
                    <th
                      scope="col"
                      class="px-3 py-3.5 text-left text-sm font-semibold text-zinc-100"
                    >
                      {{ $t("users.admin.groups.descriptionField") }}
                    </th>
                    <th
                      scope="col"
                      class="px-3 py-3.5 text-left text-sm font-semibold text-zinc-100"
                    >
                      {{ $t("users.admin.groups.members") }}
                    </th>
                    <th
                      scope="col"
                      class="px-3 py-3.5 text-left text-sm font-semibold text-zinc-100"
                    >
                      {{ $t("users.admin.groups.bannedRatings") }}
                    </th>
                    <th scope="col" class="relative py-3.5 pl-3 pr-4 sm:pr-6">
                      <span class="sr-only">
                        {{ $t("users.admin.srEditLabel") }}
                      </span>
                    </th>
                  </tr>
                </thead>
                <tbody class="divide-y divide-zinc-700">
                  <tr
                    v-for="group in groups"
                    :key="group.id"
                    class="hover:bg-zinc-800/50 transition-colors duration-150"
                  >
                    <td
                      class="whitespace-nowrap py-4 pl-4 pr-3 text-sm font-medium text-zinc-100 sm:pl-6"
                    >
                      {{ group.name }}
                    </td>
                    <td
                      class="whitespace-nowrap px-3 py-4 text-sm text-zinc-400"
                    >
                      {{ group.description || "-" }}
                    </td>
                    <td
                      class="whitespace-nowrap px-3 py-4 text-sm text-zinc-400"
                    >
                      {{ group._count.users }}
                    </td>
                    <td
                      class="whitespace-nowrap px-3 py-4 text-sm text-zinc-400"
                    >
                      {{ group._count.bannedAgeRatings }}
                    </td>
                    <td
                      class="relative whitespace-nowrap py-4 pl-3 pr-4 text-right text-sm font-medium sm:pr-6 space-x-2"
                    >
                      <NuxtLink
                        :to="`/admin/users/groups/${group.id}`"
                        class="text-blue-400 hover:text-blue-300"
                      >
                        {{ $t("common.edit") }}
                      </NuxtLink>
                      <button
                        class="text-red-400 hover:text-red-300"
                        @click="groupToDelete = group"
                      >
                        {{ $t("users.admin.groups.deleteGroup") }}
                      </button>
                    </td>
                  </tr>
                </tbody>
              </table>
            </div>
          </div>
        </div>
      </div>
    </div>

    <!-- Create Group Modal -->
    <div
      v-if="showCreateGroup"
      class="fixed inset-0 z-50 flex items-center justify-center bg-zinc-950/70"
      @click.self="showCreateGroup = false"
    >
      <div
        class="rounded-lg border border-zinc-700 bg-zinc-900 p-6 shadow-xl w-full max-w-md"
      >
        <h2 class="text-lg font-semibold text-zinc-100 mb-4">
          {{ $t("users.admin.groups.createGroup") }}
        </h2>
        <div class="space-y-4">
          <div>
            <label class="text-sm/6 font-medium text-zinc-100">
              {{ $t("users.admin.groups.name") }}
            </label>
            <input
              v-model="newGroupName"
              type="text"
              class="mt-1 block w-full rounded-md bg-zinc-800 px-3 py-1.5 text-sm text-zinc-100 outline outline-1 -outline-offset-1 outline-zinc-700 focus:outline-blue-600"
            />
          </div>
          <div>
            <label class="text-sm/6 font-medium text-zinc-100">
              {{ $t("users.admin.groups.descriptionField") }}
            </label>
            <input
              v-model="newGroupDescription"
              type="text"
              class="mt-1 block w-full rounded-md bg-zinc-800 px-3 py-1.5 text-sm text-zinc-100 outline outline-1 -outline-offset-1 outline-zinc-700 focus:outline-blue-600"
            />
          </div>
          <div class="flex justify-end gap-2">
            <button
              class="rounded-md px-3 py-2 text-sm font-semibold text-zinc-400 hover:text-zinc-300"
              @click="showCreateGroup = false"
            >
              {{ $t("cancel") }}
            </button>
            <button
              class="rounded-md bg-blue-600 px-3 py-2 text-sm font-semibold text-white hover:bg-blue-500"
              :disabled="newGroupName.length < 2"
              @click="createGroup"
            >
              {{ $t("users.admin.groups.createGroup") }}
            </button>
          </div>
        </div>
      </div>
    </div>

    <!-- Delete Group Confirm Modal -->
    <div
      v-if="groupToDelete"
      class="fixed inset-0 z-50 flex items-center justify-center bg-zinc-950/70"
      @click.self="groupToDelete = undefined"
    >
      <div
        class="rounded-lg border border-zinc-700 bg-zinc-900 p-6 shadow-xl w-full max-w-md"
      >
        <h2 class="text-lg font-semibold text-zinc-100 mb-4">
          {{ $t("users.admin.groups.deleteGroup") }}
        </h2>
        <p class="text-sm text-zinc-400 mb-4">
          {{ $t("users.admin.groups.deleteConfirm") }}
        </p>
        <div class="flex justify-end gap-2">
          <button
            class="rounded-md px-3 py-2 text-sm font-semibold text-zinc-400 hover:text-zinc-300"
            @click="groupToDelete = undefined"
          >
            {{ $t("cancel") }}
          </button>
          <button
            class="rounded-md bg-red-600 px-3 py-2 text-sm font-semibold text-white hover:bg-red-500"
            @click="deleteGroup"
          >
            {{ $t("users.admin.groups.deleteGroup") }}
          </button>
        </div>
      </div>
    </div>
  </div>
</template>

<script setup lang="ts">
import { useUsers } from "~/composables/users";
import type { AdminGroups } from "~/shared/api/shapes/AdminGroups";
import type { AdminUser } from "~/shared/api/shapes/AdminUser";
import { throwAccountLoadError } from "~/utils/account-load-error";

useHead({
  title: "Users",
});

definePageMeta({
  layout: "admin",
});

const users = useUsers();
const currentUser = useUser();

// Somebody may have used an invitation since the last visit.
await fetchUsers().catch(throwAccountLoadError);

const { problem, act } = useUserAction();
const passwordLink = ref<{ link: string; username: string }>();
const userToDisable = ref<AdminUser>();
const userToDelete = ref<AdminUser>();

/** A link with which somebody who forgot the password chooses a new one. */
async function makePasswordLink(user: AdminUser) {
  await act(user, async () => {
    // Nobody should copy the link of somebody else meanwhile.
    passwordLink.value = undefined;
    const { body } = await $registryFetch(
      "POST /api/v1/admin/users/{id}/password-link",
      { params: { id: user.id }, timeout: 15000 },
    );
    passwordLink.value = { link: body.link, username: user.username };
  });
}

async function enable(user: AdminUser) {
  await act(user, () =>
    $registryFetch("POST /api/v1/admin/users/{id}/enable", {
      params: { id: user.id },
      timeout: 15000,
    }),
  );
}

// Groups
const groups = ref<AdminGroups>();
const showCreateGroup = ref(false);
const newGroupName = ref("");
const newGroupDescription = ref("");
const groupToDelete = ref<AdminGroups[number]>();

const fetchGroups = async () => {
  groups.value = (await $registryFetch("GET /api/v1/admin/groups")).body;
};

// The server has no groups yet. Once it does, the page calls fetchGroups() here.

const createGroup = async () => {
  await $registryFetch("POST /api/v1/admin/groups", {
    body: { name: newGroupName.value, description: newGroupDescription.value },
  });
  showCreateGroup.value = false;
  newGroupName.value = "";
  newGroupDescription.value = "";
  await fetchGroups();
};

const deleteGroup = async () => {
  if (!groupToDelete.value) return;
  await $registryFetch("DELETE /api/v1/admin/groups/{id}", {
    params: { id: groupToDelete.value.id },
  });
  groupToDelete.value = undefined;
  await fetchGroups();
};
</script>
