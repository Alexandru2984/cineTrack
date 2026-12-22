import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { QuietTitles } from '@/components/QuietTitles';
import type { QuietItem } from '@/types';

const mocks = vi.hoisted(() => ({
  get: vi.fn(),
  put: vi.fn(),
  patch: vi.fn(),
  delete: vi.fn(),
}));

vi.mock('@/lib/api', () => ({
  default: mocks,
  getApiErrorMessage: (_: unknown, fallback: string) => fallback,
}));

function item(id: number, extra: Partial<QuietItem> = {}): QuietItem {
  return {
    id: `entry-${id}`,
    tmdb_id: id,
    media_type: 'tv',
    title: `Show ${id}`,
    poster_path: null,
    added_at: '2020-01-01T00:00:00Z',
    last_watched_at: new Date(Date.now() - 100 * 86_400_000).toISOString(),
    season_number: 2,
    episode_number: 4,
    ...extra,
  };
}

/** What the server still has to ask about; answers take from it. */
let waiting: QuietItem[];
const PAGE = 2;

function show() {
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <MemoryRouter>
        <QuietTitles />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const open = async () =>
  userEvent.click(await screen.findByRole('button', { name: /Still watching these/ }));
const press = (name: string) => userEvent.click(screen.getByRole('button', { name }));
const answered = (url: string) => {
  const id = url.split('/')[2];
  waiting = waiting.filter((entry) => entry.id !== id);
};

beforeEach(() => {
  vi.clearAllMocks();
  waiting = [1, 2, 3].map((id) => item(id));
  mocks.get.mockImplementation(async () => ({
    data: { total: waiting.length, items: waiting.slice(0, PAGE) },
  }));
  mocks.put.mockImplementation(async (url: string) => answered(url));
  mocks.patch.mockImplementation(async (url: string) => answered(url));
  mocks.delete.mockResolvedValue({});
});

describe('QuietTitles', () => {
  it('is not there when nothing was left alone', async () => {
    waiting = [];
    show();
    await waitFor(() => expect(mocks.get).toHaveBeenCalled());
    expect(screen.queryByRole('button')).not.toBeInTheDocument();
  });

  it('asks about one title at a time until there are none, past the first page', async () => {
    show();
    expect(await screen.findByText('3 titles untouched for two months')).toBeInTheDocument();
    await open();
    expect(screen.getByRole('link', { name: 'Show 1' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: 'Show 2' })).not.toBeInTheDocument();
    expect(screen.getByText('1 of 3')).toBeInTheDocument();
    expect(screen.getByText('Last watched 3 months ago')).toBeInTheDocument();
    expect(screen.getByText('Next is S02E04')).toBeInTheDocument();

    await press('Keep');
    expect(mocks.put).toHaveBeenCalledWith('/tracking/entry-1/keep');
    await press('Pause');
    expect(mocks.patch).toHaveBeenCalledWith('/tracking/entry-2', { status: 'on_hold' });
    expect(await screen.findByRole('link', { name: 'Show 3' })).toBeInTheDocument();
    expect(screen.getByText('3 of 3')).toBeInTheDocument();
    await press('Drop');
    expect(mocks.patch).toHaveBeenCalledWith('/tracking/entry-3', { status: 'dropped' });
    expect(await screen.findByText(/^All done/)).toBeInTheDocument();
  });

  it('takes an answer back and asks again', async () => {
    show();
    await open();
    await press('Drop');
    expect(screen.getByText(/“Show 1” is dropped/)).toBeInTheDocument();
    await press('Undo');
    expect(screen.getByRole('link', { name: 'Show 1' })).toBeInTheDocument();
    expect(mocks.patch).toHaveBeenLastCalledWith('/tracking/entry-1', { status: 'watching' });
    await waitFor(() => expect(mocks.delete).toHaveBeenCalledWith('/tracking/entry-1/keep'));
  });

  it('asks again when the answer could not be saved', async () => {
    mocks.put.mockRejectedValue(new Error('offline'));
    show();
    await open();
    await press('Keep');
    expect(await screen.findByText('Could not save. Try again.')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Show 1' })).toBeInTheDocument();
    expect(screen.getByText('1 of 3')).toBeInTheDocument();
  });

  it('says when something was never started', async () => {
    waiting = [item(1, { last_watched_at: null })];
    show();
    expect(await screen.findByText('One title untouched for two months')).toBeInTheDocument();
    await open();
    expect(screen.getByText(/^Added \d+ years ago, never started$/)).toBeInTheDocument();
    expect(screen.queryByText(/^Next is/)).not.toBeInTheDocument();
  });
});
