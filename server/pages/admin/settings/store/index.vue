<template>
  <form class="space-y-4" @submit.prevent="() => saveSettings()">
    <div class="pb-4 border-b border-zinc-700">
      <h2 class="text-xl font-semibold text-zinc-100">
        {{ $t("settings.admin.store.title") }}
      </h2>

      <h3 class="text-base font-medium text-zinc-400 mb-3 m-x-0">
        {{ $t("settings.admin.store.showGamePanelTextDecoration") }}
      </h3>
      <ul class="flex gap-3">
        <li class="inline-block">
          <OptionWrapper
            :active="showGamePanelTextDecoration"
            @click="setShowTitleDescription(true)"
          >
            <div class="flex">
              <GamePanel
                :animate="false"
                :game="game"
                :default-placeholder="true"
              />
            </div>
          </OptionWrapper>
        </li>
        <li class="inline-block">
          <OptionWrapper
            :active="!showGamePanelTextDecoration"
            @click="setShowTitleDescription(false)"
          >
            <div class="flex">
              <GamePanel
                :game="game"
                :show-title-description="false"
                :animate="false"
                :default-placeholder="true"
              />
            </div>
          </OptionWrapper>
        </li>
      </ul>
    </div>

    <LoadingButton
      type="submit"
      class="inline-flex w-full shadow-sm sm:w-auto"
      :loading="saving"
      :disabled="!allowSave"
    >
      {{ allowSave ? $t("common.save") : $t("common.saved") }}
    </LoadingButton>
  </form>
</template>

<script setup lang="ts">
import { failureMessage, readFailure } from "~/shared/api/error";
import { throwAccountLoadError } from "~/utils/account-load-error";

const { t } = useI18n();

definePageMeta({
  layout: "admin",
});

useHead({
  title: t("settings.admin.title"),
});

const { body: settings } = await $registryFetch("GET /api/v1/settings").catch(
  throwAccountLoadError,
);
const {
  body: { game },
} = await $registryFetch("GET /api/v1/admin/settings/dummy-data").catch(
  throwAccountLoadError,
);

const allowSave = ref(false);

const showGamePanelTextDecoration = ref<boolean>(
  settings.store.showGamePanelTextDecoration,
);

function setShowTitleDescription(value: boolean) {
  showGamePanelTextDecoration.value = value;
  allowSave.value = true;
}

const saving = ref<boolean>(false);
async function saveSettings() {
  saving.value = true;
  try {
    await $registryFetch("PATCH /api/v1/admin/settings", {
      body: {
        store: {
          showGamePanelTextDecoration: showGamePanelTextDecoration.value,
        },
      },
    });
  } catch (e) {
    createModal(
      ModalType.Notification,
      {
        title: `Failed to save settings.`,
        description: failureMessage(readFailure(e)),
      },
      (_, c) => c(),
    );
  }
  saving.value = false;
  allowSave.value = false;
}
</script>
