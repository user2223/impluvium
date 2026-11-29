import { IconsLinuxLogo, IconsWindowsLogo, IconsMacLogo } from "#components";
import type { Platform } from "~/shared/api/shapes/Platform";

export const PLATFORM_ICONS = {
  Linux: IconsLinuxLogo,
  Windows: IconsWindowsLogo,
  macOS: IconsMacLogo,
} satisfies Record<Platform, unknown>;
