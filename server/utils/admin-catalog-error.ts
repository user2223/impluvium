// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import { sessionContext } from "~/composables/session-context";
import { failureMessage, readFailure } from "~/shared/api/error";

export function adminCatalogError(title: string) {
  const { signal } = sessionContext();
  return (error: unknown): never => {
    if (
      !signal.aborted &&
      !(error instanceof DOMException && error.name === "AbortError")
    ) {
      createModal(
        ModalType.Notification,
        { title, description: failureMessage(readFailure(error)) },
        (_, close) => close(),
      );
    }
    throw error;
  };
}
