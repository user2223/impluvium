// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { RegistryFetch } from "../../../../server/shared/api/client";
import type {
  LibraryFolderOutcome,
  LibraryFolderUse,
  LibrarySource,
  LibrarySourceState,
} from "../../../../server/shared/api/shapes";

declare const fetch: RegistryFetch;

export const states: Record<LibrarySourceState, string> = {
  ready: "",
  empty: "",
  notFound: "",
  notReadable: "",
  noAnswer: "",
  outside: "",
};
export const uses: Record<LibraryFolderUse, string> = {
  source: "",
  removedSource: "",
  game: "",
  innerSource: "",
};

const { body: list } = await fetch("GET /api/v1/admin/library/sources");
export const places: string[] = [list.libraryDir, `${list.uid}:${list.gid}`];
export const sources: LibrarySource[] = list.sources;

const { body: games } = await fetch("GET /api/v1/admin/library", {
  query: { query: "half", source: "source", skip: "50", limit: "50", sort: "added", order: "desc" },
});
export const names: string[] = games.results.map(({ name, sourceName }) => `${name} ${sourceName}`);

const fields = { name: "Games", folder: "/library" };
const { body: added } = await fetch("POST /api/v1/admin/library/sources", { body: fields });
export const answer: string =
  added.status === "saved" ? added.source.folder : `${added.by} ${added.name}`;
await fetch("PATCH /api/v1/admin/library/sources", { body: { id: "source", ...fields } });

const params = { id: "source" };
const { body: contents } = await fetch("GET /api/v1/admin/library/sources/{id}/folders", { params });
export const found: string[] = contents.folders.map(({ folder, name }) => `${folder}: ${name}`);
const { body: created } = await fetch("POST /api/v1/admin/library/sources/{id}/games", {
  params,
  body: { folder: "/library", games: [{ folder: "Half_Life", name: "Half Life" }] },
});
export const outcomes: LibraryFolderOutcome[] = created.status === "added" ? created.outcomes : [];
await fetch("POST /api/v1/admin/game/{id}/archive", { params });
const removed = await fetch("POST /api/v1/admin/library/sources/{id}/archive", { params });
export const removedStatus: 204 = removed.status;

// @ts-expect-error A source has a folder, not options.
await fetch("POST /api/v1/admin/library/sources", { body: { name: "Games", options: {} } });
// @ts-expect-error Changing takes the id in the body.
await fetch("PATCH /api/v1/admin/library/sources", { params, body: fields });
// @ts-expect-error A source is archived, never deleted.
await fetch("DELETE /api/v1/admin/library/sources", { body: { id: "source" } });
