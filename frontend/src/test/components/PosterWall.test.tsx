import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { PosterWall } from '@/components/PosterWall';

const mocks = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), delete: vi.fn() }));

vi.mock('@/lib/api', () => ({
  default: { get: mocks.get, post: mocks.post, delete: mocks.delete },
  getApiErrorMessage: (_: unknown, fallback: string) => fallback,
}));

const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
const invalidated = vi.spyOn(client, 'invalidateQueries');

function show(startOpen = true) {
  return render(
    <QueryClientProvider client={client}>
      <MemoryRouter>
        <PosterWall startOpen={startOpen} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const poster = (name: string | RegExp) => screen.findByRole('button', { name });

beforeEach(() => {
  vi.clearAllMocks();
  mocks.get.mockResolvedValue({
    // The same number for a film and a series, as TMDB does.
    data: Array.from({ length: 30 }, (_, index) => ({
      id: Math.floor(index / 2) + 1,
      media_type: index % 2 ? 'tv' : 'movie',
      title: `${index % 2 ? 'Series' : 'Film'} ${Math.floor(index / 2) + 1}`,
      poster_path: '/p.jpg',
    })),
  });
  mocks.post.mockImplementation(async (_: string, body: { tmdb_id: number; media_type: string }) => ({
    data: { id: `${body.media_type}-${body.tmdb_id}` },
  }));
  mocks.delete.mockResolvedValue({});
});

describe('PosterWall', () => {
  it('asks for nothing until it is opened', async () => {
    show(false);
    expect(mocks.get).not.toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: /What have you seen so far/ }));
    expect(await poster('Film 1')).toBeInTheDocument();
  });

  it('marks what is tapped as seen without a date, and refreshes the page once', async () => {
    show();
    await userEvent.click(await poster('Film 1'));
    await userEvent.click(await poster('Series 1'));
    expect(await poster('Film 1, seen')).toHaveAttribute('aria-pressed', 'true');
    expect(mocks.post.mock.calls.map(([, body]) => body)).toEqual([
      { tmdb_id: 1, media_type: 'movie', status: 'completed', seen_before: true },
      { tmdb_id: 1, media_type: 'tv', status: 'completed', seen_before: true },
    ]);
    expect(invalidated).not.toHaveBeenCalled();

    await userEvent.click(screen.getByRole('button', { name: 'Done' }));
    expect(screen.queryByRole('list')).not.toBeInTheDocument();
    await waitFor(() => expect(invalidated).toHaveBeenCalledWith({ queryKey: ['stats'] }));
    expect(invalidated.mock.calls.filter(([to]) => to?.queryKey?.[0] === 'stats')).toHaveLength(1);
  });

  it('puts titles on the watchlist in the other mode', async () => {
    show();
    await poster('Film 1');
    await userEvent.click(screen.getByRole('button', { name: 'Want to watch' }));
    await userEvent.click(await poster('Film 2'));
    expect(await poster('Film 2, on your watchlist')).toBeInTheDocument();
    expect(mocks.post).toHaveBeenCalledWith('/tracking', {
      tmdb_id: 2,
      media_type: 'movie',
      status: 'plan_to_watch',
    });
  });

  it('takes a wrong tap back with everything it recorded', async () => {
    show();
    await userEvent.click(await poster('Film 1'));
    await userEvent.click(await poster('Film 1, seen'));
    expect(await poster('Film 1')).toHaveAttribute('aria-pressed', 'false');
    expect(mocks.delete).toHaveBeenCalledWith('/tracking/movie-1', { params: { forget: true } });
    expect(screen.queryByRole('button', { name: /^Done/ })).not.toBeInTheDocument();
  });

  it('unmarks what could not be saved and says which', async () => {
    mocks.post.mockRejectedValue(new Error('offline'));
    show();
    await userEvent.click(await poster('Film 1'));
    expect(await screen.findByText('Could not save “Film 1”. Try again.')).toBeInTheDocument();
    expect(await poster('Film 1')).toHaveAttribute('aria-pressed', 'false');
  });

  it('shows the rest when asked', async () => {
    show();
    await poster('Film 1');
    expect(screen.queryByRole('button', { name: 'Film 15' })).not.toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Show more' }));
    expect(await poster('Film 15')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Show more' })).not.toBeInTheDocument();
  });
});
