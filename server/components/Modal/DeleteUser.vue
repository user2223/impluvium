<template>
  <ModalTemplate :model-value="true" @update:model-value="emit('close')">
    <template #default>
      <DialogTitle as="h3" class="text-lg font-bold font-display text-zinc-100">
        {{ $t("users.admin.deleteUser", [user.username]) }}
      </DialogTitle>
      <template v-if="preview">
        <p class="text-sm text-zinc-400">
          {{ $t("users.admin.deleteDescription") }}
        </p>
        <!-- The account itself needs no mention. -->
        <DeletionImpact :impact="{ ...preview.impact, users: 0 }" />
        <p class="text-sm font-bold text-red-500">
          {{ $t("common.cannotUndo") }}
        </p>
      </template>
      <p v-if="problem" role="alert" class="text-sm text-red-600">
        {{ problem }}
      </p>
    </template>
    <template #buttons>
      <LoadingButton
        v-if="preview || busy"
        :loading="busy"
        class="bg-red-600 text-white hover:bg-red-500"
        @click="() => remove()"
      >
        {{ $t("common.delete") }}
      </LoadingButton>
      <LoadingButton v-else :loading="false" @click="() => load()">
        {{ $t("auth.link.retry") }}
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
import type { PurgePreview } from "~/shared/api/shapes/PurgePreview";

const props = defineProps<{ user: AdminUser }>();
const emit = defineEmits<{ close: [] }>();

const { busy, problem, act } = useUserAction();
const preview = ref<Extract<PurgePreview, { status: "ready" }>>();

/** Shows what goes with the account, as it is now. */
async function load() {
  preview.value = undefined;
  const { now } = await act(props.user, async () => {
    const { body } = await $registryFetch(
      "GET /api/v1/admin/users/{id}/purge-impact",
      { params: { id: props.user.id }, timeout: 15000 },
    );
    if (body.status === "ready") preview.value = body;
  });
  if (now === null) emit("close");
}

async function remove() {
  const impactToken = preview.value?.impactToken;
  if (!impactToken || busy.value) return;
  const { done, now } = await act(props.user, () =>
    $registryFetch("POST /api/v1/admin/users/{id}/purge", {
      params: { id: props.user.id },
      body: { impactToken },
      timeout: 30000,
    }),
  );
  if (done || now === null) {
    emit("close");
    return;
  }
  const reason = problem.value;
  if (!reason) return;
  // The next attempt confirms what there is now.
  await load();
  problem.value ??= reason;
}

onMounted(load);
</script>
