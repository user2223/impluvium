import type { AdminUserList } from "~/shared/api/shapes/AdminUserList";

export const useUsers = () =>
  useState<AdminUserList | undefined>("users", () => undefined);

export const fetchUsers = async () => {
  const users = useUsers();
  const newValue = (await $registryFetch("GET /api/v1/admin/users")).body;
  users.value = newValue;
  return newValue;
};
