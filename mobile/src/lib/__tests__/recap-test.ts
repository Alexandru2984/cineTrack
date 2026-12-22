import { setFormatLocaleTag } from '@/lib/format';
import { isRecapSeason, partOfDay, recapYear, weekdayName } from '@/lib/recap';

describe('recap dates', () => {
  it('opens on the year that just ended for the whole of January', () => {
    expect(recapYear(new Date(2026, 11, 31))).toBe(2026);
    expect(recapYear(new Date(2027, 0, 31))).toBe(2026);
    expect(recapYear(new Date(2027, 1, 1))).toBe(2027);
  });

  it('is announced from December to the middle of January', () => {
    expect(isRecapSeason(new Date(2026, 10, 30))).toBe(false);
    expect(isRecapSeason(new Date(2026, 11, 1))).toBe(true);
    expect(isRecapSeason(new Date(2027, 0, 15, 23))).toBe(true);
    expect(isRecapSeason(new Date(2027, 0, 16))).toBe(false);
  });

  it('names the part of the day and the weekday', () => {
    expect([4, 5, 12, 17, 22].map(partOfDay)).toEqual([
      'night',
      'morning',
      'afternoon',
      'evening',
      'night',
    ]);
    setFormatLocaleTag('ro-RO');
    expect(weekdayName(7)).toBe('Duminică');
    setFormatLocaleTag('en-US');
    expect(weekdayName(1)).toBe('Monday');
  });
});
