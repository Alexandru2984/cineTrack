import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import MediaDetail from '@/pages/MediaDetail';

const mocks = vi.hoisted(() => ({
  useEpisodes: vi.fn(),
  useWatchedEpisodes: vi.fn(),
  useShowWatchProgress: vi.fn(),
  createTracking: vi.fn(),
  markEpisodeWatched: vi.fn(),
  unmarkEpisodeWatched: vi.fn(),
  markSeasonWatched: vi.fn(),
  markEpisodesWatchedThrough: vi.fn(),
  rewatchSeason: vi.fn(),
  rewatchShow: vi.fn(),
  rewatchMovie: vi.fn(),
  useTrackingLookup: vi.fn(),
}));

vi.mock('react-router', async (importOriginal) => {
  const actual = await importOriginal<typeof import('react-router')>();
  return {
    ...actual,
    useParams: () => ({ id: '1399' }),
    useSearchParams: () => [new URLSearchParams('type=tv')],
  };
});

vi.mock('@/components/TitleCardButton', () => ({
  TitleCardButton: (props: object) => <div data-testid="card">{JSON.stringify(props)}</div>,
}));

vi.mock('@/components/TitleRating', () => ({
  TitleRating: ({ rating }: { rating: number | null }) => <div>Stars: {String(rating)}</div>,
}));

vi.mock('@/hooks/useMedia', () => ({
  useMediaDetail: () => ({
    data: {
      id: '1399',
      tmdb_id: 1399,
      media_type: 'tv',
      title: 'Test Show',
      original_title: null,
      overview: 'A test overview.',
      poster_path: null,
      backdrop_path: null,
      release_date: '2020-01-01',
      status: 'Returning Series',
      genres: [],
      runtime_minutes: 45,
      vote_average: 8.2,
    },
    isLoading: false,
  }),
  useSeasons: () => ({
    data: [
      { id: 'specials', season_number: 0, name: 'Specials', episode_count: 1, air_date: null },
      { id: 'season-1', season_number: 1, name: 'Season 1', episode_count: 2, air_date: null },
      { id: 'season-2', season_number: 2, name: 'Season 2', episode_count: 2, air_date: null },
    ],
  }),
  useEpisodes: (...args: unknown[]) => mocks.useEpisodes(...args),
  useWatchProviders: () => ({ data: undefined, isLoading: false }),
  useCommunityRating: () => ({ data: undefined, isLoading: false }),
}));

vi.mock('@/hooks/useTracking', () => ({
  useCreateTracking: () => ({
    mutate: mocks.createTracking,
    isPending: false,
    error: null,
  }),
  useWatchedEpisodes: (...args: unknown[]) => mocks.useWatchedEpisodes(...args),
  useShowWatchProgress: (...args: unknown[]) => mocks.useShowWatchProgress(...args),
  useTrackingLookup: (...args: unknown[]) => mocks.useTrackingLookup(...args),
  useMarkEpisodeWatched: () => ({
    mutate: mocks.markEpisodeWatched,
    isPending: false,
    error: null,
  }),
  useUnmarkEpisodeWatched: () => ({
    mutate: mocks.unmarkEpisodeWatched,
    isPending: false,
    error: null,
  }),
  // Rewatching is offered at three levels; the page reads all of them even
  // when the fixture is not finished, so the mock has to carry them.
  useRewatchSeason: () => ({ mutate: mocks.rewatchSeason, isPending: false, error: null }),
  useRewatchShow: () => ({ mutate: mocks.rewatchShow, isPending: false, error: null }),
  useRewatchMovie: () => ({ mutate: mocks.rewatchMovie, isPending: false, error: null }),
  useMarkSeasonWatched: () => ({
    mutate: mocks.markSeasonWatched,
    isPending: false,
    error: null,
  }),
  useMarkEpisodesWatchedThrough: () => ({
    mutate: mocks.markEpisodesWatchedThrough,
    isPending: false,
    error: null,
  }),
}));

describe('MediaDetail episode tracking', () => {
  const renderPage = () => render(<MemoryRouter><MediaDetail /></MemoryRouter>);

  beforeEach(() => {
    vi.clearAllMocks();
    mocks.useEpisodes.mockReturnValue({
      data: [
        {
          id: 'episode-1',
          episode_number: 1,
          name: 'Pilot',
          overview: 'The first episode.',
          runtime_minutes: 42,
          air_date: '2020-01-01',
          still_path: null,
        },
        {
          id: 'episode-2',
          episode_number: 2,
          name: 'Second',
          overview: null,
          runtime_minutes: 44,
          air_date: '2020-01-08',
          still_path: null,
        },
      ],
      isLoading: false,
    });
    mocks.useWatchedEpisodes.mockReturnValue({ data: [1] });
    mocks.useShowWatchProgress.mockReturnValue({
      data: [
        {
          season_number: 1,
          episode_count: 2,
          available_episode_count: 2,
          watched_count: 2,
        },
        {
          season_number: 2,
          episode_count: 2,
          available_episode_count: 2,
          watched_count: 1,
        },
      ],
    });
    mocks.useTrackingLookup.mockReturnValue({ data: null });
  });

  it('restores the saved tracking status from the server', () => {
    mocks.useTrackingLookup.mockReturnValue({
      data: { status: 'plan_to_watch' },
    });
    renderPage();

    expect(mocks.useTrackingLookup).toHaveBeenCalledWith(1399, 'tv');
    expect(screen.getByRole('button', { name: 'Plan to Watch' })).toHaveAttribute(
      'aria-pressed',
      'true',
    );
  });

  it('offers the stars once a title is finished, or while it has a rating to clear', () => {
    const tracked = (status: string, rating: number | null) => {
      mocks.useTrackingLookup.mockReturnValue({ data: { id: 'entry', status, rating } });
      const { unmount } = renderPage();
      const stars = screen.queryByText(/^Stars/)?.textContent ?? null;
      unmount();
      return stars;
    };

    expect(tracked('watching', null)).toBeNull();
    expect(tracked('completed', null)).toBe('Stars: null');
    expect(tracked('completed', 8)).toBe('Stars: 8');
    expect(tracked('watching', 8)).toBe('Stars: 8');
  });

  it('selects seasons and marks only unwatched episodes', async () => {
    const user = userEvent.setup();
    renderPage();

    const seasonOne = screen.getByRole('tab', { name: /Season 1/ });
    expect(seasonOne).toHaveAttribute('aria-selected', 'true');
    // A watched episode stays actionable: the control is a toggle, so its
    // tooltip names what a click would do rather than restating the state.
    // It used to be disabled, which left no way to undo a mistap.
    const watchedToggle = screen.getByTitle('Remove from watched');
    expect(watchedToggle).toBeEnabled();
    expect(watchedToggle).toHaveAttribute('aria-pressed', 'true');

    await user.click(screen.getByRole('tab', { name: /Season 2/ }));
    expect(mocks.useEpisodes).toHaveBeenLastCalledWith('1399', 2);

    await user.click(screen.getByTitle('Mark watched'));
    expect(mocks.markEpisodeWatched).toHaveBeenCalledWith({
      tmdbId: 1399,
      seasonNumber: 2,
      episodeNumber: 2,
    });
  });

  it('unmarks a watched episode after confirmation', async () => {
    const user = userEvent.setup();
    renderPage();

    await user.click(screen.getByTitle('Remove from watched'));
    // Confirmed rather than immediate: the control sits in a scrollable list on
    // touch, where a stray tap would otherwise discard a watch record.
    expect(mocks.unmarkEpisodeWatched).not.toHaveBeenCalled();

    await user.click(
      screen.getByRole('button', { name: 'Remove from watched' }),
    );
    // Second argument is the mutation's onSuccess wiring, which closes the
    // dialog; only the payload is this test's business.
    expect(mocks.unmarkEpisodeWatched).toHaveBeenCalledWith(
      { tmdbId: 1399, seasonNumber: 1, episodeNumber: 1 },
      expect.anything(),
    );
  });

  it('offers to mark previous episodes when the selected episode leaves gaps', async () => {
    const user = userEvent.setup();
    mocks.useWatchedEpisodes.mockReturnValue({ data: [] });
    mocks.useShowWatchProgress.mockReturnValue({
      data: [
        {
          season_number: 1,
          episode_count: 2,
          available_episode_count: 2,
          watched_count: 0,
        },
      ],
    });
    renderPage();

    await user.click(screen.getAllByTitle('Mark watched')[1]);
    expect(screen.getByRole('dialog', { name: 'Mark S01E02 watched?' })).toBeVisible();

    await user.click(screen.getByRole('button', { name: 'This and previous' }));
    expect(mocks.markEpisodesWatchedThrough).toHaveBeenCalledWith(
      {
        tmdbId: 1399,
        seasonNumber: 1,
        episodeNumber: 2,
      },
      expect.objectContaining({ onSuccess: expect.any(Function) }),
    );
    expect(mocks.markEpisodeWatched).not.toHaveBeenCalled();
  });

  /** A finished season used to end in a disabled button saying so.
   *
   *  The model always allowed a second viewing — no unique constraint, and the
   *  TV Time import brings rewatches in — but nothing in the interface could
   *  add one, at any level. The moment somebody is most likely to want it is
   *  exactly the moment the old button went dead. */
  it('offers to watch a finished season again', async () => {
    const user = userEvent.setup();
    // Every episode of the season already seen.
    mocks.useWatchedEpisodes.mockReturnValue({ data: [1, 2], isLoading: false });
    renderPage();

    const again = await screen.findByRole('button', { name: /watch season again/i });
    await user.click(again);

    expect(mocks.rewatchSeason).toHaveBeenCalledWith(
      expect.objectContaining({ seasonNumber: 1 }),
    );
    // And it is not the idempotent one, which would have recorded nothing.
    expect(mocks.markSeasonWatched).not.toHaveBeenCalled();
  });

  it('confirms marking every available episode in a season', async () => {
    const user = userEvent.setup();
    renderPage();

    await user.click(screen.getByRole('button', { name: 'Mark season watched' }));
    expect(screen.getByRole('dialog', { name: 'Mark Season 1 watched?' })).toBeVisible();

    await user.click(screen.getByRole('button', { name: 'Mark season' }));
    expect(mocks.markSeasonWatched).toHaveBeenCalledWith(
      {
        tmdbId: 1399,
        seasonNumber: 1,
      },
      expect.objectContaining({ onSuccess: expect.any(Function) }),
    );
  });

  it('offers a picture of the title, of its own kind', () => {
    renderPage();
    expect(JSON.parse(screen.getByTestId('card').textContent ?? '')).toMatchObject({
      path: '1399',
      type: 'tv',
      name: '1399',
    });
  });
});
