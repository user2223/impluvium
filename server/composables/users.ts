import type { AdminUserList } from "~/shared/api/shapes/AdminUserList";

export const useUsers = () =>
  useState<AdminUserList | undefined>("users", () => undefined);

export const fetchUsers = async () => {
  const users = useUsers();
  const { body: newValue } = await $registryFetch("GET /api/v1/admin/users", {
    timeout: 15000,
  });
  users.value = newValue;
  return newValue;
};
