import { File } from 'expo-file-system';
import * as Sharing from 'expo-sharing';

import { apiRequest } from '@/lib/api';
import { setFormatLocaleTag } from '@/lib/format';
import { isRecapSeason, partOfDay, recapYear, shareRecapCard, weekdayName } from '@/lib/recap';

jest.mock('@/lib/api', () => ({ apiRequest: jest.fn() }));
jest.mock('expo-sharing', () => ({ isAvailableAsync: jest.fn(), shareAsync: jest.fn() }));
jest.mock('expo-file-system', () => {
  const file = {
    uri: 'file:///cache/vazute-2026.png',
    exists: true,
    create: jest.fn(),
    write: jest.fn(),
    delete: jest.fn(),
  };
  return { Paths: { cache: 'cache' }, File: jest.fn(() => file) };
});

const file = () => jest.mocked(File).mock.results[0].value;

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

describe('sharing the recap picture', () => {
  const card = new Uint8Array([0x89, 0x50]);

  beforeEach(() => {
    jest.clearAllMocks();
    jest.mocked(Sharing.isAvailableAsync).mockResolvedValue(true);
    jest.mocked(apiRequest).mockResolvedValue(card);
  });

  it('hands the picture over as a PNG and keeps no copy', async () => {
    await shareRecapCard(2026, 'ro');
    expect(apiRequest).toHaveBeenCalledWith(
      expect.stringContaining('/stats/me/wrapped/card.png?year=2026&lang=ro'),
      expect.objectContaining({ responseType: 'bytes' }),
    );
    expect(file().write).toHaveBeenCalledWith(card);
    expect(Sharing.shareAsync).toHaveBeenCalledWith(
      'file:///cache/vazute-2026.png',
      expect.objectContaining({ mimeType: 'image/png' }),
    );
    expect(file().delete).toHaveBeenCalled();
  });

  it('removes the picture even when sharing fails', async () => {
    jest.mocked(Sharing.shareAsync).mockRejectedValue(new Error('no'));
    await expect(shareRecapCard(2026, 'ro')).rejects.toThrow('no');
    expect(file().delete).toHaveBeenCalled();
  });

  it('asks the server for nothing when the phone cannot share', async () => {
    jest.mocked(Sharing.isAvailableAsync).mockResolvedValue(false);
    await expect(shareRecapCard(2026, 'ro')).rejects.toThrow();
    expect(apiRequest).not.toHaveBeenCalled();
  });
});
