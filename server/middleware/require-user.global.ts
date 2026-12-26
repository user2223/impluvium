const whitelistedPrefixes = ["/auth", "/api", "/setup"];
const requireAdmin = ["/admin"];
// The server does not serve the store yet. Whoever wants to go there, also
// with an old bookmark, gets to the news.
const unfinished = ["/", "/store"];

export default defineNuxtRouteMiddleware(async (to, _from) => {
  const error = useError();
  if (error.value !== undefined) return;
  if (whitelistedPrefixes.findIndex((e) => to.fullPath.startsWith(e)) != -1)
    return;

  const user = useUser();
  if (user.value === undefined) {
    await initializeUser();
  }
  if (!user.value) {
    return navigateTo({
      path: "/auth/signin",
      query: { redirect: to.fullPath },
    });
  }
  if (unfinished.includes(to.path)) {
    return navigateTo({ path: "/news" });
  }
  if (
    requireAdmin.findIndex((e) => to.fullPath.startsWith(e)) != -1 &&
    !user.value.admin
  ) {
    return navigateTo({ path: "/" });
  }
});
