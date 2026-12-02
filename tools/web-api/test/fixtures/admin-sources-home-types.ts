// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryFetch } from "../../../../server/shared/api/client";
import type {
  LibraryBackend,
  LibrarySourceCreate,
  WorkingLibrarySource,
} from "../../../../server/shared/api/shapes";
import { sourceUtilization } from "../../../../server/utils/source-utilization";

declare const fetch: RegistryFetch;
declare const token: string;
const headers = { Authorization: token };
const options: LibrarySourceCreate["options"] = { baseDir: "library" };
const backend: LibraryBackend = "Filesystem";
const name = "Sample";

export const backendLabels: Record<LibraryBackend, string> = {
  Filesystem: "Filesystem",
  FlatFilesystem: "Flat filesystem",
};

const { body: initialSources } = await fetch("GET /api/v1/admin/library/sources", { headers });
const { body: home } = await fetch("GET /api/v1/admin/home");
export const displayedSources = [...initialSources, ...home.sources].map((source) => ({
  label: backendLabels[source.backend],
  utilization: sourceUtilization(source.fsStats),
}));

const { body: created } = await fetch("POST /api/v1/admin/library/sources", {
  body: { name, backend, options },
  headers,
});
const { body: updated } = await fetch("PATCH /api/v1/admin/library/sources", {
  body: { id: created.id, name, options },
  headers,
});
export const patchedWithoutStats: WorkingLibrarySource = {
  id: updated.id, name, backend, options, working: true,
};
const deleted = await fetch("DELETE /api/v1/admin/library/sources", {
  body: { id: updated.id },
  headers,
});
export const deletionStatus: 204 = deleted.status;
export const deletionBody: undefined = deleted.body;

// @ts-expect-error Filesystem byte counts are decimal strings.
sourceUtilization({ totalSpace: 10, freeSpace: "8" });
// @ts-expect-error Filesystem statistics can be absent but cannot be null.
sourceUtilization(null);
// @ts-expect-error Source creation requires options to be a JSON object.
await fetch("POST /api/v1/admin/library/sources", { body: { name, backend, options: [] } });
// @ts-expect-error Editing uses the source id, with no backend in the body.
await fetch("PATCH /api/v1/admin/library/sources", { body: { id: created.id, name, backend, options } });
// @ts-expect-error Deletion takes the id in the body.
await fetch("DELETE /api/v1/admin/library/sources", { params: { id: updated.id } });
