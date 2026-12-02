import { $registryFetch } from "./request";
import type { Collection, DefaultCollection } from "../shared/api/shapes";

export const useCollections = async () => {
  const state = useState<Collection[]>("collections");
  if (state.value === undefined) {
    state.value = (await $registryFetch("GET /api/v1/collection")).body;
  }

  return state;
};

export async function refreshCollection(id: string) {
  const state = useState<Collection[]>("collections");
  const { body: collection } = await $registryFetch(
    "GET /api/v1/collection/{id}",
    {
      params: { id },
    },
  );
  const index = state.value.findIndex((e) => e.id == id);
  if (index == -1) {
    state.value.push(collection);
    return;
  }
  state.value[index] = collection;
}

export const useLibrary = async () => {
  const state = useState<DefaultCollection>("library");
  if (state.value === undefined) {
    await refreshLibrary();
  }

  return state;
};

export async function refreshLibrary() {
  const state = useState<DefaultCollection>("library");
  state.value = (await $registryFetch("GET /api/v1/collection/default")).body;
}
