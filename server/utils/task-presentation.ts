/** Stored task errors are JSON. Only the known message fields are rendered. */
export function readTaskError(value: unknown) {
  if (value === null || typeof value !== "object") return;
  const { title, description } = value as Record<string, unknown>;
  const heading = typeof title === "string" ? title : undefined;
  const message = typeof description === "string" ? description : undefined;
  if (heading !== undefined || message !== undefined) {
    return { title: heading, description: message };
  }
}

/** Task producers emit a label followed by a link to a page in this app. */
export function parseTaskActions(actions: readonly string[]) {
  return actions.flatMap((action) => {
    const separator = action.indexOf(":");
    if (separator < 1) return [];
    const name = action.slice(0, separator);
    const link = action.slice(separator + 1);
    if (!link.startsWith("/") || link.startsWith("//") || /[\s\\]/.test(link)) {
      return [];
    }
    return [{ name, link }];
  });
}
