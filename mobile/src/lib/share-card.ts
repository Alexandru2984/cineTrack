import { File, Paths } from 'expo-file-system';
import * as Sharing from 'expo-sharing';

import { apiRequest } from '@/lib/api';
import { ApiError, withQuery } from '@/lib/http';

/** Fetch a picture the server draws and hand it to the share sheet. */
export async function shareCard(
  path: string,
  params: Record<string, string | number | undefined>,
  name: string,
) {
  if (!(await Sharing.isAvailableAsync())) {
    throw new ApiError('File sharing is not available on this device', 0);
  }
  const card = await apiRequest<Uint8Array>(withQuery(path, params), {
    responseType: 'bytes',
    timeoutMs: 60_000,
  });

  const file = new File(Paths.cache, `vazute-${name}.png`);
  try {
    file.create({ overwrite: true });
    file.write(card);
    await Sharing.shareAsync(file.uri, { mimeType: 'image/png', UTI: 'public.png' });
  } finally {
    // The receiving app keeps its own copy; the cache keeps none.
    if (file.exists) file.delete();
  }
}
