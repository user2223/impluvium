/** This presentation hint never grants API permissions. */
export function isClientRequest() {
  return navigator.userAgent.startsWith("impluvium-desktop/");
}
