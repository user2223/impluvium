<template>
  <ModalTemplate :model-value="true" @update:model-value="emit('close')">
    <template #default>
      <DialogTitle as="h3" class="text-lg font-bold font-display text-zinc-100">
        {{ $t("users.admin.disableUser", { username: user.username }) }}
      </DialogTitle>
      <p class="text-sm text-zinc-400">
        {{ $t("users.admin.disableDescription") }}
      </p>
      <p v-if="user.admin" class="text-sm font-bold text-zinc-200">
        {{ $t("users.admin.disableAdminDescription") }}
      </p>
      <p v-if="problem" role="alert" class="text-sm text-red-600">
        {{ problem }}
      </p>
    </template>
    <template #buttons>
      <LoadingButton
        :loading="busy"
        class="bg-red-600 text-white hover:bg-red-500"
        @click="() => disable()"
      >
        {{ $t("users.admin.disable") }}
      </LoadingButton>
      <button
        type="button"
        class="inline-flex items-center rounded-md bg-zinc-800 px-3 py-2 text-sm font-semibold font-display text-white hover:bg-zinc-700"
        @click="() => emit('close')"
      >
        {{ $t("cancel") }}
      </button>
    </template>
  </ModalTemplate>
</template>

<script setup lang="ts">
import { DialogTitle } from "@headlessui/vue";
import type { AdminUser } from "~/shared/api/shapes/AdminUser";

const props = defineProps<{ user: AdminUser }>();
const emit = defineEmits<{ close: [] }>();

const { busy, problem, act } = useUserAction();

async function disable() {
  const { done, now } = await act(props.user, () =>
    $registryFetch("POST /api/v1/admin/users/{id}/disable", {
      params: { id: props.user.id },
      timeout: 15000,
    }),
  );
  if (done || now === null || now?.enabled === false) emit("close");
}
</script>
