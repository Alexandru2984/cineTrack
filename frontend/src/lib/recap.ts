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

/** A calendar date from the server, which is a day and not a moment: parsed as
 *  UTC and shown as UTC, so no timezone can move it to the day before. */
export function formatDay(date: string, tag: string): string {
  return new Date(`${date}T00:00:00Z`).toLocaleDateString(tag, {
    day: 'numeric',
    month: 'long',
    timeZone: 'UTC',
  });
}

/** `weekday` is ISO, 1 for Monday. 2024 began on one. */
export function weekdayName(weekday: number, tag: string): string {
  return new Date(Date.UTC(2024, 0, weekday)).toLocaleDateString(tag, {
    weekday: 'long',
    timeZone: 'UTC',
  });
}

export function languageName(code: string, tag: string): string {
  // TMDB's own code for Chinese dialects it does not tell apart.
  const known = code === 'cn' ? 'zh' : code;
  try {
    return new Intl.DisplayNames([tag], { type: 'language' }).of(known) ?? code;
  } catch {
    return code;
  }
}
