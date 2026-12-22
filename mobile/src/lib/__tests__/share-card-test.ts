import { File } from 'expo-file-system';
import * as Sharing from 'expo-sharing';

import { apiRequest } from '@/lib/api';
import { shareCard } from '@/lib/share-card';

jest.mock('@/lib/api', () => ({ apiRequest: jest.fn() }));
jest.mock('expo-sharing', () => ({ isAvailableAsync: jest.fn(), shareAsync: jest.fn() }));
jest.mock('expo-file-system', () => {
  const file = {
    uri: 'file:///cache/vazute-1399.png',
    exists: true,
    create: jest.fn(),
    write: jest.fn(),
    delete: jest.fn(),
  };
  return { Paths: { cache: 'cache' }, File: jest.fn(() => file) };
});

const file = () => jest.mocked(File).mock.results[0].value;

describe('sharing a picture', () => {
  const card = new Uint8Array([0x89, 0x50]);

  beforeEach(() => {
    jest.clearAllMocks();
    jest.mocked(Sharing.isAvailableAsync).mockResolvedValue(true);
    jest.mocked(apiRequest).mockResolvedValue(card);
  });

  it('hands the picture over as a PNG and keeps no copy', async () => {
    await shareCard('/media/1399/card.png', { type: 'tv', lang: 'ro', language: undefined }, '1399');
    expect(apiRequest).toHaveBeenCalledWith(
      '/media/1399/card.png?type=tv&lang=ro',
      expect.objectContaining({ responseType: 'bytes' }),
    );
    expect(file().write).toHaveBeenCalledWith(card);
    expect(Sharing.shareAsync).toHaveBeenCalledWith(
      'file:///cache/vazute-1399.png',
      expect.objectContaining({ mimeType: 'image/png' }),
    );
    expect(file().delete).toHaveBeenCalled();
  });

  it('removes the picture even when sharing fails', async () => {
    jest.mocked(Sharing.shareAsync).mockRejectedValue(new Error('no'));
    await expect(shareCard('/media/1399/card.png', { type: 'tv', lang: 'ro', language: undefined }, '1399')).rejects.toThrow('no');
    expect(file().delete).toHaveBeenCalled();
  });

  it('asks the server for nothing when the phone cannot share', async () => {
    jest.mocked(Sharing.isAvailableAsync).mockResolvedValue(false);
    await expect(shareCard('/media/1399/card.png', { type: 'tv', lang: 'ro', language: undefined }, '1399')).rejects.toThrow();
    expect(apiRequest).not.toHaveBeenCalled();
  });
});
