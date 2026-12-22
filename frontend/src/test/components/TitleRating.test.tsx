import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, expect, it, vi } from 'vitest';

import { TitleRating } from '@/components/TitleRating';

const mocks = vi.hoisted(() => ({ patch: vi.fn() }));

vi.mock('@/lib/api', () => ({
  default: { patch: mocks.patch },
  getApiErrorMessage: (_: unknown, fallback: string) => fallback,
}));

const client = new QueryClient();
const stars = (rating: number | null) => (
  <QueryClientProvider client={client}>
    <TitleRating trackingId="entry" rating={rating} />
  </QueryClientProvider>
);
const show = (rating: number | null) => render(stars(rating));

beforeEach(() => {
  vi.clearAllMocks();
  mocks.patch.mockResolvedValue({ data: {} });
});

it('rates with one tap and clears with another', async () => {
  show(null);
  expect(screen.queryByRole('button', { name: 'Clear rating' })).not.toBeInTheDocument();

  await userEvent.click(screen.getByRole('button', { name: 'Rate 8 out of 10' }));
  expect(mocks.patch).toHaveBeenCalledWith('/tracking/entry', { rating: 8 });
  expect(screen.getByText('Your rating: 8/10')).toBeInTheDocument();
  expect(screen.getByRole('button', { name: 'Rate 8 out of 10' })).toHaveAttribute(
    'aria-pressed',
    'true',
  );

  await userEvent.click(screen.getByRole('button', { name: 'Clear rating' }));
  expect(mocks.patch).toHaveBeenLastCalledWith('/tracking/entry', { rating: null });
  expect(screen.getByText('Rate it, if you like')).toBeInTheDocument();
});

it('follows a rating changed somewhere else afterwards', async () => {
  const { rerender } = show(null);
  await userEvent.click(screen.getByRole('button', { name: 'Rate 8 out of 10' }));
  rerender(stars(8));
  expect(screen.getByText('Your rating: 8/10')).toBeInTheDocument();
  rerender(stars(null));
  expect(screen.getByText('Rate it, if you like')).toBeInTheDocument();
});

it('goes back to the saved rating when a new one is refused', async () => {
  mocks.patch.mockRejectedValue(new Error('offline'));
  show(6);
  await userEvent.click(screen.getByRole('button', { name: 'Rate 9 out of 10' }));
  expect(await screen.findByRole('alert')).toHaveTextContent('Could not save the rating.');
  expect(screen.getByText('Your rating: 6/10')).toBeInTheDocument();
});
