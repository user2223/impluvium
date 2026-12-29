// SPDX-FileCopyrightText: 2026 the impluvium contributors
// SPDX-License-Identifier: AGPL-3.0-only

/** What a picture may have at most. A larger one is made smaller. */
export interface PictureLimit {
  width: number;
  height: number;
  bytes: number;
}

/** A page of the store shows 50 of them. */
export const COVER_LIMIT: PictureLimit = {
  width: 600,
  height: 900,
  bytes: 150_000,
};
export const WIDE_LIMIT: PictureLimit = {
  width: 1920,
  height: 1080,
  bytes: 600_000,
};

/** The size in which a picture fits, with its proportions. It never grows. */
export function fitted(
  { width, height }: { width: number; height: number },
  limit: PictureLimit,
) {
  const scale = Math.min(1, limit.width / width, limit.height / height);
  return {
    width: Math.max(1, Math.round(width * scale)),
    height: Math.max(1, Math.round(height * scale)),
  };
}

/**
 * Makes a picture small enough for the pages that show it. One that is small
 * enough stays as it is. Fails for a file that the browser cannot show.
 */
export async function shrinkPicture(
  picture: Blob,
  limit: PictureLimit,
): Promise<Blob> {
  const bitmap = await createImageBitmap(picture);
  try {
    const { width, height } = fitted(bitmap, limit);
    const fits = width === bitmap.width && height === bitmap.height;
    if (fits && picture.size <= limit.bytes) return picture;
    const canvas = document.createElement("canvas");
    canvas.width = width;
    canvas.height = height;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("There is no canvas to draw on.");
    // A JPEG has no transparency. This is the colour of the pages.
    context.fillStyle = "#18181b";
    context.fillRect(0, 0, width, height);
    context.imageSmoothingQuality = "high";
    context.drawImage(bitmap, 0, 0, width, height);
    const smaller = await new Promise<Blob | null>((resolve) =>
      canvas.toBlob(resolve, "image/jpeg", 0.82),
    );
    if (!smaller) throw new Error("The picture could not be written.");
    return fits && smaller.size >= picture.size ? picture : smaller;
  } finally {
    bitmap.close();
  }
}
