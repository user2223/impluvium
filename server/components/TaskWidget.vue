<template>
  <div
    v-if="task"
    class="flex w-full items-center justify-between space-x-6 p-6"
  >
    <div class="flex-1 truncate">
      <div class="flex items-center space-x-1">
        <TaskStateIcon :state="task.state" />
        <h3 class="truncate text-sm font-medium text-zinc-100">
          {{ task.name }}
        </h3>
      </div>
      <div class="mt-2 w-full rounded-full overflow-hidden bg-zinc-900">
        <div
          :style="{ width: `${task.progress}%` }"
          class="bg-blue-600 h-[3px] transition-all"
        />
      </div>
      <NuxtLink
        type="button"
        :href="`/admin/task/${task.id}`"
        class="mt-3 ml-1 rounded-md text-xs font-medium text-zinc-100 hover:text-zinc-300 focus:outline-none focus:ring-2 focus:ring-zinc-100 focus:ring-offset-2"
      >
        <i18n-t keypath="tasks.admin.viewTask" tag="span" scope="global">
          <template #arrow>
            <span aria-hidden="true">{{ $t("chars.arrow") }}</span>
          </template>
        </i18n-t>
      </NuxtLink>
    </div>
  </div>
</template>

<script setup lang="ts">
const props = defineProps<{ id: string }>();
const emit = defineEmits<{ ended: [] }>();

const { task, refused } = useTask(props.id);
watch([task, refused], () => {
  if (refused.value || (task.value && hasTaskEnded(task.value))) emit("ended");
});
</script>
