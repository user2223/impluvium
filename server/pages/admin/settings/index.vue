<template>
  <div>
    <form class="space-y-4 max-w-2xl" @submit.prevent="save">
      <div class="pb-4 border-b border-zinc-700 mt-2 space-y-4">
        <h2 class="text-xl font-semibold text-zinc-100">
          {{ $t("settings.admin.general.title") }}
        </h2>

        <div>
          <label
            for="serverName"
            class="block text-sm/6 font-medium text-zinc-100"
            >{{ $t("settings.admin.general.serverName") }}</label
          >
          <input
            id="serverName"
            v-model="serverName"
            type="text"
            name="serverName"
            required
            maxlength="40"
            :placeholder="$t('settings.admin.general.serverNamePlaceholder')"
            class="mt-2 block w-full rounded-md bg-zinc-800 px-3 py-1.5 text-base text-zinc-100 outline outline-1 -outline-offset-1 outline-zinc-700 placeholder:text-zinc-400 focus:outline focus:outline-2 focus:-outline-offset-2 focus:outline-blue-600 sm:text-sm/6"
          />
        </div>

        <fieldset>
          <legend class="block text-sm/6 font-medium text-zinc-100">
            {{ $t("settings.admin.general.logo") }}
          </legend>
          <p class="text-sm text-zinc-400">
            {{ $t("settings.admin.general.logoDescription") }}
          </p>
          <ul class="flex gap-3">
            <li class="w-40 flex flex-col items-center">
              <div class="flex items-center max-w-25 mt-2 mb-2 h-full">
                <ImageUpload
                  :hover-text="$t('settings.admin.general.uploadLogo')"
                  :open-modal="() => (uploading = true)"
                  :object-id="customLogo"
                  :image-alt="$t('settings.admin.general.applicationLogo')"
                />
              </div>
              <label class="flex items-center gap-x-1 text-zinc-100 text-sm">
                <input
                  v-model="logo"
                  type="radio"
                  name="logo"
                  :value="customLogo"
                  :disabled="customLogo === null"
                />
                {{ $t("settings.admin.general.customLogo") }}
              </label>
            </li>
            <li class="w-40 flex flex-col items-center">
              <div class="flex w-25 mt-2 mb-2 h-full">
                <DropLogo />
              </div>
              <label class="flex items-center gap-x-1 text-zinc-100 text-sm">
                <input v-model="logo" type="radio" name="logo" :value="null" />
                {{ $t("settings.admin.general.defaultLogo") }}
              </label>
            </li>
          </ul>
        </fieldset>
      </div>

      <p v-if="problem" role="alert" class="text-sm text-red-500">
        {{ problem }}
      </p>
      <LoadingButton
        type="submit"
        class="inline-flex w-full shadow-sm sm:w-auto"
        :loading="saving"
        :disabled="!changed"
      >
        {{ changed ? $t("common.save") : $t("common.saved") }}
      </LoadingButton>
    </form>

    <ModalUploadFile
      v-model="uploading"
      :target="{ key: 'POST /api/v1/admin/settings/logo' }"
      accept="image/jpeg,image/png,image/webp"
      @logo-upload="offer"
    />
  </div>
</template>

<script setup lang="ts">
import { failureText } from "~/shared/api/error";
import type { AdminSettingsLogo } from "~/shared/api/shapes/AdminSettingsLogo";
import { throwAccountLoadError } from "~/utils/account-load-error";

const { t } = useI18n();

definePageMeta({
  layout: "admin",
});

useHead({
  title: t("settings.admin.title"),
});

const {
  body: { generalSettings: current },
} = await $registryFetch("GET /api/v1/settings").catch(throwAccountLoadError);

const serverName = ref(current.serverName);
/** Without a logo of its own the server shows the one of the product. */
const logo = ref<string | null>(current.mLogoObjectId);
/** Stays on offer while the other one is chosen. */
const customLogo = ref<string | null>(current.mLogoObjectId);
const changed = computed(
  () =>
    serverName.value.trim() !== current.serverName ||
    logo.value !== current.mLogoObjectId,
);

const uploading = ref(false);
function offer({ id }: AdminSettingsLogo) {
  customLogo.value = id;
  logo.value = id;
}

const saving = ref(false);
const problem = ref<string>();
async function save() {
  if (saving.value) return;
  saving.value = true;
  problem.value = undefined;
  try {
    await $registryFetch("PATCH /api/v1/admin/settings", {
      body: {
        generalSettings: {
          serverName: serverName.value,
          mLogoObjectId: logo.value,
        },
      },
    });
    // The header, the footer and the icon of the page read them only once.
    window.location.reload();
  } catch (failure) {
    problem.value = failureText(failure, t("errors.unknown"));
    saving.value = false;
  }
}
</script>
