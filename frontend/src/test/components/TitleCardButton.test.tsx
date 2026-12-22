import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, it, vi } from 'vitest';

import { TitleCardButton } from '@/components/TitleCardButton';

const mocks = vi.hoisted(() => ({ get: vi.fn(), saveFile: vi.fn() }));

vi.mock('@/lib/api', () => ({ default: { get: mocks.get } }));
vi.mock('@/lib/download', () => ({ saveFile: mocks.saveFile }));

const CARD = new Blob(['png'], { type: 'image/png' });

beforeEach(() => {
  vi.clearAllMocks();
  mocks.get.mockResolvedValue({ data: CARD });
});

it('draws the picture once, and again when the rating on it changes', async () => {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const button = (says: string) => (
    <QueryClientProvider client={client}>
      <TitleCardButton path="1399" type="tv" says={says} name="1399" />
    </QueryClientProvider>
  );
  const { rerender } = render(button('completed:8'));
  const download = () => userEvent.click(screen.getByRole('button', { name: 'Download picture' }));

  await download();
  await waitFor(() => expect(mocks.saveFile).toHaveBeenCalledWith(CARD, 'vazute-1399.png'));
  expect(mocks.get).toHaveBeenCalledWith('/media/1399/card.png', {
    params: { type: 'tv', lang: 'en', language: 'en-US' },
    responseType: 'blob',
  });
  await download();
  await waitFor(() => expect(mocks.saveFile).toHaveBeenCalledTimes(2));
  expect(mocks.get).toHaveBeenCalledOnce();

  rerender(button('completed:9'));
  await download();
  await waitFor(() => expect(mocks.get).toHaveBeenCalledTimes(2));
});
