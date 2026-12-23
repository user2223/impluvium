<template>
  <div v-if="user" class="mx-auto max-w-2xl lg:mx-0">
    <h2
      class="mt-2 text-xl font-semibold tracking-tight text-zinc-100 sm:text-3xl"
    >
      {{ user.displayName }}
    </h2>
    <dl class="mt-6 grid grid-cols-[auto_1fr] gap-x-8 gap-y-2 text-sm">
      <template v-for="row in rows" :key="row.label">
        <dt class="font-medium text-zinc-400">{{ row.label }}</dt>
        <dd class="text-zinc-100">{{ row.value }}</dd>
      </template>
    </dl>
    <AuthChangePassword class="mt-10" :username="user.username" />
  </div>
</template>

<script setup lang="ts">
const { t } = useI18n();
const user = useUser();

const rows = computed(() =>
  user.value
    ? [
        { label: t("auth.username"), value: user.value.username },
        { label: t("setup.email"), value: user.value.email },
        {
          label: t("account.overview.role"),
          value: user.value.admin
            ? t("account.overview.administrator")
            : t("account.overview.user"),
        },
      ]
    : [],
);
</script>
