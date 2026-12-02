// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

import type { LibraryModel } from "~/prisma/client/models";
import type { FilesystemStats } from "../utils/files";

type Source = Pick<LibraryModel, "id" | "name" | "backend" | "options">;

export type WorkingLibrarySource = Source & {
  working: boolean;
  fsStats?: FilesystemStats;
};

export function workingLibrarySource(
  { id, name, backend, options }: Source,
  working: boolean,
  stats?: FilesystemStats,
): WorkingLibrarySource {
  return {
    id,
    name,
    backend,
    options,
    working,
    ...(stats === undefined ? {} : { fsStats: stats }),
  };
}
