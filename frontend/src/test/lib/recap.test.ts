import { describe, expect, it } from 'vitest';

import { formatDay, isRecapSeason, languageName, partOfDay, recapYear, weekdayName } from '@/lib/recap';

describe('recap dates', () => {
  it('opens on the year that just ended for the whole of January', () => {
    expect(recapYear(new Date(2026, 11, 31))).toBe(2026);
    expect(recapYear(new Date(2027, 0, 1))).toBe(2026);
    expect(recapYear(new Date(2027, 0, 31))).toBe(2026);
    expect(recapYear(new Date(2027, 1, 1))).toBe(2027);
  });

  it('is announced from December to the middle of January', () => {
    expect(isRecapSeason(new Date(2026, 10, 30))).toBe(false);
    expect(isRecapSeason(new Date(2026, 11, 1))).toBe(true);
    expect(isRecapSeason(new Date(2027, 0, 15, 23))).toBe(true);
    expect(isRecapSeason(new Date(2027, 0, 16))).toBe(false);
  });

  it('names days without moving them between timezones', () => {
    expect(formatDay('2026-06-06', 'en-US')).toBe('June 6');
    expect(formatDay('2026-01-01', 'ro-RO')).toBe('1 ianuarie');
    expect(weekdayName(1, 'en-US')).toBe('Monday');
    expect(weekdayName(7, 'ro-RO')).toBe('duminică');
  });

  it('splits the day at the hours people would', () => {
    expect([22, 0, 4].map(partOfDay)).toEqual(['night', 'night', 'night']);
    expect([5, 11].map(partOfDay)).toEqual(['morning', 'morning']);
    expect([12, 16].map(partOfDay)).toEqual(['afternoon', 'afternoon']);
    expect([17, 21].map(partOfDay)).toEqual(['evening', 'evening']);
  });

  it('names a language, and shows the code of one it cannot name', () => {
    expect(languageName('ja', 'en-US')).toBe('Japanese');
    expect(languageName('cn', 'en-US')).toBe('Chinese');
    expect(languageName('not a code', 'en-US')).toBe('not a code');
  });
});
