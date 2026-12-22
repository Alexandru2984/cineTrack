import { File, Paths } from 'expo-file-system';
import * as Sharing from 'expo-sharing';

import { apiRequest } from '@/lib/api';
import { getFormatLocaleTag } from '@/lib/format';
import { ApiError, withQuery } from '@/lib/http';

/** The year a recap opens on. In January that is still the one that just ended:
 *  the new one has nothing in it yet. */
export function recapYear(now = new Date()): number {
  return now.getMonth() === 0 ? now.getFullYear() - 1 : now.getFullYear();
}

/** Whether the recap is worth announcing: December and the first half of January. */
export function isRecapSeason(now = new Date()): boolean {
  return now.getMonth() === 11 || (now.getMonth() === 0 && now.getDate() <= 15);
}

export type PartOfDay = 'night' | 'morning' | 'afternoon' | 'evening';

export function partOfDay(hour: number): PartOfDay {
  if (hour < 5 || hour >= 22) return 'night';
  if (hour < 12) return 'morning';
  if (hour < 17) return 'afternoon';
  return 'evening';
}

/** `weekday` is ISO, 1 for Monday. 2024 began on one. */
export function weekdayName(weekday: number): string {
  const name = new Intl.DateTimeFormat(getFormatLocaleTag(), { weekday: 'long' }).format(
    new Date(2024, 0, weekday, 12),
  );
  return name.charAt(0).toUpperCase() + name.slice(1);
}

/** Null where the engine cannot name languages, which Hermes on Android cannot
 *  in every version: a list of codes would say less than no list. */
export function languageName(code: string): string | null {
  // TMDB's own code for Chinese dialects it does not tell apart.
  const known = code === 'cn' ? 'zh' : code;
  try {
    const name = new Intl.DisplayNames([getFormatLocaleTag()], { type: 'language' }).of(known);
    return name && name !== known ? name : null;
  } catch {
    return null;
  }
}

/** Fetch the year's picture and hand it to the share sheet. */
export async function shareRecapCard(year: number, language: string) {
  if (!(await Sharing.isAvailableAsync())) {
    throw new ApiError('File sharing is not available on this device', 0);
  }
  const card = await apiRequest<Uint8Array>(
    withQuery('/stats/me/wrapped/card.png', {
      year,
      lang: language,
      utc_offset_minutes: -new Date().getTimezoneOffset(),
    }),
    { responseType: 'bytes', timeoutMs: 60_000 },
  );

  const file = new File(Paths.cache, `vazute-${year}.png`);
  try {
    file.create({ overwrite: true });
    file.write(card);
    await Sharing.shareAsync(file.uri, { mimeType: 'image/png', UTI: 'public.png' });
  } finally {
    // The receiving app keeps its own copy; the cache keeps none.
    if (file.exists) file.delete();
  }
}
