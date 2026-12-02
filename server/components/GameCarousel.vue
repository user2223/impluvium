<template>
  <div ref="currentComponent">
    <VueCarousel :items-to-show="singlePage" :items-to-scroll="singlePage">
      <VueSlide
        v-for="(game, gameIdx) in games"
        :key="gameIdx"
        class="justify-start"
      >
        <GamePanel
          :game="game"
          :href="game ? `/store/${game.id}` : undefined"
          :show-title-description="showGamePanelTextDecoration"
        />
      </VueSlide>

      <template #addons>
        <VueNavigation />
      </template>
    </VueCarousel>
  </div>
</template>

<script setup lang="ts">
import { $registryFetch } from "~/composables/request";
import type { FeaturedGame } from "~/shared/api/shapes";

const props = defineProps<{
  items: Array<FeaturedGame>;
  min?: number;
  width?: number;
}>();

const {
  body: {
    store: { showGamePanelTextDecoration },
  },
} = await $registryFetch("GET /api/v1/settings");

const currentComponent = ref<HTMLDivElement>();

const min = computed(() => Math.max(props.min ?? 8, props.items.length));
const games: Ref<Array<FeaturedGame | undefined>> = computed(() =>
  Array(min.value)
    .fill(0)
    .map((_, i) => props.items[i]),
);

const singlePage = ref(2);
const sizeOfCard = 192 + 10;

const handleResize = () => {
  singlePage.value =
    (props.width ??
      currentComponent.value?.parentElement?.clientWidth ??
      window.innerWidth) / sizeOfCard;
};

onMounted(() => {
  handleResize();
  window.addEventListener("resize", handleResize);
});

onBeforeUnmount(() => {
  window.removeEventListener("resize", handleResize);
});
</script>
