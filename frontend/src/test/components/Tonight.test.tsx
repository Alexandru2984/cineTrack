import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { Tonight } from '@/components/Tonight';
import type { TonightPick, TonightResponse } from '@/types';

const mocks = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), delete: vi.fn() }));

vi.mock('@/lib/api', () => ({
  default: { get: mocks.get, post: mocks.post, delete: mocks.delete },
  getApiErrorMessage: (_: unknown, fallback: string) => fallback,
}));

function pick(id: number, extra: Partial<TonightPick> = {}): TonightPick {
  return {
    media_id: `media-${id}`,
    tmdb_id: id,
    media_type: 'movie',
    title: `Title ${id}`,
    poster_path: null,
    release_date: '2019-05-01',
    runtime_minutes: 105,
    vote_average: 8.14,
    added_at: '2023-03-10T12:00:00Z',
    next_episode: null,
    reason: { kind: 'on_list' },
    services: [],
    ...extra,
  };
}

let tonight: TonightResponse;
let providers: Record<string, unknown>;

function show(startWith?: string) {
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <MemoryRouter>
        <Tonight startWith={startWith} />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const open = () =>
  userEvent.click(screen.getByRole('button', { name: /What do I watch tonight/ }));
const titles = () =>
  within(screen.getByRole('list'))
    .getAllByRole('link')
    .map((link) => link.textContent);
const requests = () =>
  mocks.get.mock.calls
    .filter(([url]) => url === '/media/tonight')
    .map(([, config]) => config.params);

beforeEach(() => {
  vi.clearAllMocks();
  tonight = {
    picks: [1, 2, 3, 4, 5].map((id) => pick(id)),
    genres: [
      { key: 'anime', name: 'Anime', count: 4 },
      { key: '35', name: 'Comedy', count: 1 },
    ],
    has_services: true,
    friends: [],
  };
  providers = { region: 'RO', link: null, stream: [], rent: [], buy: [] };
  mocks.get.mockImplementation(async (url: string) => ({
    data: url === '/media/tonight' ? tonight : providers,
  }));
  mocks.post.mockResolvedValue({});
  mocks.delete.mockResolvedValue({});
});

describe('Tonight', () => {
  it('asks for nothing until it is pressed, then shows three', async () => {
    show();
    expect(mocks.get).not.toHaveBeenCalled();

    await open();
    expect(await screen.findByText('Title 1')).toBeInTheDocument();
    expect(titles()).toEqual(['Title 1', 'Title 2', 'Title 3']);
    expect(requests()).toEqual([
      { language: 'en-US', media_type: undefined, genre: undefined },
    ]);
  });

  it('goes through the others and starts over, without asking again', async () => {
    show();
    await open();
    await screen.findByText('Title 1');

    await userEvent.click(screen.getByRole('button', { name: 'Others' }));
    expect(titles()).toEqual(['Title 4', 'Title 5']);
    await userEvent.click(screen.getByRole('button', { name: 'Others' }));
    expect(titles()).toEqual(['Title 1', 'Title 2', 'Title 3']);
    expect(requests()).toHaveLength(1);
  });

  it('narrows by time and by genre, and lets go of a genre', async () => {
    show();
    await open();
    await userEvent.click(await screen.findByRole('button', { name: 'An episode' }));
    await userEvent.click(screen.getByRole('button', { name: 'Anime' }));
    await waitFor(() =>
      expect(requests().at(-1)).toEqual({ language: 'en-US', media_type: 'tv', genre: 'anime' }),
    );
    expect(screen.getByRole('button', { name: 'Anime' })).toHaveAttribute('aria-pressed', 'true');

    await userEvent.click(screen.getByRole('button', { name: 'Anime' }));
    expect(screen.getByRole('button', { name: 'Anime' })).toHaveAttribute('aria-pressed', 'false');
    expect(screen.getByRole('button', { name: 'An episode' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
  });

  it('says why each one is there', async () => {
    const watched = new Date(Date.now() - 3 * 86_400_000).toISOString();
    tonight.picks = [
      pick(1, { reason: { kind: 'taste', genres: ['Anime', 'Adventure'] } }),
      pick(2, { reason: { kind: 'well_rated' } }),
      pick(3, {
        media_type: 'tv',
        runtime_minutes: 24,
        reason: { kind: 'next_episode' },
        next_episode: { season_number: 2, episode_number: 5, last_watched_at: watched },
      }),
      pick(4),
    ];
    show();
    await open();

    expect(await screen.findByText('Your taste: Anime, Adventure')).toBeInTheDocument();
    expect(screen.getByText('Rated 8.1 on TMDB')).toBeInTheDocument();
    expect(screen.getByText('You were watching this 3 days ago')).toBeInTheDocument();
    expect(screen.getByText('S02E05 · 24m · 2019')).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Others' }));
    expect(screen.getByText('On your list since March 2023')).toBeInTheDocument();
  });

  it('says where to watch: streaming first, then paid, then nowhere', async () => {
    const service = (id: number, name: string) => ({
      provider_id: id,
      name,
      logo_path: `/${id}.png`,
    });
    const answers: Record<string, unknown> = {
      1: { region: 'RO', stream: [service(8, 'Netflix')], rent: [service(2, 'Apple TV')], buy: [] },
      2: { region: 'RO', stream: [], rent: [service(2, 'Apple TV')], buy: [service(2, 'Apple TV')] },
      3: { region: 'RO', stream: [], rent: [], buy: [] },
    };
    mocks.get.mockImplementation(async (url: string) => ({
      data: url === '/media/tonight' ? tonight : answers[url.split('/')[2]],
    }));
    show();
    await open();

    const [first, second, third] = await screen.findAllByRole('listitem');
    expect(await within(first).findByAltText('Netflix')).toBeInTheDocument();
    expect(within(first).queryByAltText('Apple TV')).not.toBeInTheDocument();
    expect(await within(second).findAllByAltText('Apple TV')).toHaveLength(1);
    expect(within(second).getByText('Rent or buy on')).toBeInTheDocument();
    expect(await within(third).findByText('Not on any service listed for Romania')).toBeInTheDocument();
  });

  it('puts the next one in place of a dismissed title, and takes it back', async () => {
    show();
    await open();
    await userEvent.click(
      await screen.findByRole('button', { name: 'Not interested in Title 2' }),
    );
    expect(mocks.post).toHaveBeenCalledWith('/media/discovery/dismiss/movie/2');
    expect(titles()).toEqual(['Title 1', 'Title 3', 'Title 4']);
    expect(screen.getByText(/stays on your list/)).toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: 'Undo' }));
    expect(mocks.delete).toHaveBeenCalledWith('/media/discovery/dismiss/movie/2');
    expect(titles()).toEqual(['Title 1', 'Title 2', 'Title 3']);
  });

  it('puts a title back when dismissing it fails', async () => {
    mocks.post.mockRejectedValue(new Error('offline'));
    show();
    await open();
    await userEvent.click(
      await screen.findByRole('button', { name: 'Not interested in Title 2' }),
    );
    expect(await screen.findByText('Could not save that. Try again.')).toBeInTheDocument();
    expect(titles()).toEqual(['Title 1', 'Title 2', 'Title 3']);
  });

  it('tells an empty list from filters that match nothing', async () => {
    tonight = { picks: [], genres: [], has_services: true, friends: [] };
    show();
    await open();
    expect(await screen.findByText(/Nothing to pick from yet/)).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Search for a title' })).toHaveAttribute(
      'href',
      '/search',
    );

    await userEvent.click(screen.getByRole('button', { name: 'A film' }));
    await userEvent.click(await screen.findByRole('button', { name: 'Clear filters' }));
    expect(await screen.findByText(/Nothing to pick from yet/)).toBeInTheDocument();
  });

  it('can be retried after a failure', async () => {
    mocks.get.mockRejectedValueOnce(new Error('offline'));
    show();
    await open();
    await userEvent.click(await screen.findByRole('button', { name: 'Retry' }));
    expect(await screen.findByText('Title 1')).toBeInTheDocument();
  });

  it('says which of their own services a title is on, and does not look further', async () => {
    tonight.picks = [
      pick(1, { services: [{ provider_id: 8, name: 'Netflix', logo_path: '/n.jpg' }] }),
    ];
    show();
    await open();

    expect(await screen.findByText('You have it on')).toBeInTheDocument();
    expect(screen.getByRole('img', { name: 'Netflix' })).toBeInTheDocument();
    expect(mocks.get.mock.calls.some(([url]) => url.includes('watch-providers'))).toBe(false);
    expect(screen.queryByRole('link', { name: 'Pick your services' })).not.toBeInTheDocument();
  });

  it('offers to pick services to those who have not', async () => {
    tonight.has_services = false;
    show();
    await open();

    expect(await screen.findByRole('link', { name: 'Pick your services' })).toHaveAttribute(
      'href',
      '/settings#services',
    );
  });

  it('looks for something for two, and goes back to one', async () => {
    tonight.friends = ['ana', 'mihai'];
    show();
    await open();
    await userEvent.click(await screen.findByRole('button', { name: /A film/ }));
    tonight = {
      ...tonight,
      picks: [
        pick(6, { reason: { kind: 'on_both' } }),
        pick(7, {
          media_type: 'tv',
          reason: { kind: 'on_both' },
          next_episode: { season_number: 2, episode_number: 3, last_watched_at: '2026-01-01T00:00:00Z' },
        }),
        pick(8, { reason: { kind: 'new_to_friend' } }),
      ],
    };
    await userEvent.click(screen.getByRole('button', { name: 'With @ana' }));

    expect(await screen.findByText('On both your lists')).toBeInTheDocument();
    expect(screen.getByText('You are both at this episode')).toBeInTheDocument();
    expect(screen.getByText('On your list, new to @ana')).toBeInTheDocument();
    // What narrowed the member's own list says nothing about the two of them.
    expect(requests().at(-1)).toMatchObject({ with: 'ana', media_type: undefined });

    tonight.picks = [];
    await userEvent.click(screen.getByRole('button', { name: 'With @mihai' }));
    expect(await screen.findByText(/Nothing the two of you could start/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'Just me' }));
    expect(screen.queryByText(/What is only on theirs/)).not.toBeInTheDocument();
  });

  it('opens by itself for who comes from a friend, also when that is over', async () => {
    const scrolled = vi.fn();
    Element.prototype.scrollIntoView = scrolled;
    mocks.get.mockRejectedValueOnce(new Error('gone'));
    show('ana');
    expect(await screen.findByRole('alert')).toBeInTheDocument();
    expect(requests()[0].with).toBe('ana');
    expect(scrolled).toHaveBeenCalled();
    await userEvent.click(screen.getByRole('button', { name: 'Just me' }));
    expect(await screen.findByText('Title 1')).toBeInTheDocument();
  });
});
