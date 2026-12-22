import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import Dashboard from '@/pages/Dashboard';

const mocks = vi.hoisted(() => ({
  useDiscovery: vi.fn(),
  refetchDiscovery: vi.fn(),
  stats: undefined as Record<string, number> | undefined,
}));

vi.mock('@/hooks/useMedia', () => ({
  useDiscovery: () => mocks.useDiscovery(),
  useDismissRecommendation: () => ({ mutate: vi.fn(), isPending: false }),
}));

vi.mock('@/hooks/useStats', () => ({
  useMyStats: () => ({ data: mocks.stats }),
  useHeatmap: () => ({ data: [] }),
}));

vi.mock('@/hooks/useSocial', () => ({
  useActivityFeed: () => ({ data: [], isLoading: false, isError: false }),
}));

vi.mock('@/hooks/useTracking', () => ({
  useTrackingLookupBatch: () => ({ data: [] }),
}));

vi.mock('@/store/auth', () => ({
  useAuthStore: (selector: (state: { user: { username: string } }) => unknown) =>
    selector({ user: { username: 'dashboard-user' } }),
}));

vi.mock('@/components/MediaCard', () => ({
  MediaCard: ({ item }: { item: { title?: string; name?: string } }) => (
    <div>{item.title ?? item.name}</div>
  ),
}));

vi.mock('@/components/ActivityList', () => ({
  ActivityList: () => <div>Activity fixture</div>,
}));

vi.mock('@/components/PosterWall', () => ({ PosterWall: () => <div>Posters fixture</div> }));

vi.mock('@/components/Tonight', () => ({
  Tonight: () => <div>Tonight fixture</div>,
}));

vi.mock('@/components/UpNextEpisodes', () => ({
  UpNextEpisodes: () => <div>Up Next fixture</div>,
}));

vi.mock('react-calendar-heatmap', () => ({
  default: () => <div>Heatmap fixture</div>,
}));

describe('Dashboard discovery', () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.stats = undefined;
    mocks.useDiscovery.mockReturnValue({
      data: {
        recommendations: [
          { id: 1, media_type: 'movie', title: 'Alegerea dramatica' },
        ],
        personalized: true,
        recommendation_basis: ['Drama', 'Thriller'],
        popular_movies: [{ id: 2, media_type: 'movie', title: 'Popular Movie' }],
        popular_shows: [{ id: 3, media_type: 'tv', name: 'Popular Show' }],
      },
      isLoading: false,
      isError: false,
      isFetching: false,
      refetch: mocks.refetchDiscovery,
    });
  });

  it('offers something for tonight only to somebody with a list', () => {
    const stats = { library_size: 0, total_movies: 0, total_shows: 0, total_episodes: 0, total_hours: 0 };
    mocks.stats = { ...stats, current_streak: 0 };
    const { rerender } = render(<MemoryRouter><Dashboard /></MemoryRouter>);
    expect(screen.queryByText('Tonight fixture')).not.toBeInTheDocument();

    mocks.stats = { ...mocks.stats, library_size: 1 };
    rerender(<MemoryRouter><Dashboard /></MemoryRouter>);
    expect(screen.getByText('Tonight fixture')).toBeVisible();
  });

  it('renders personalized and popular local shelves', () => {
    render(<MemoryRouter><Dashboard /></MemoryRouter>);

    expect(screen.getByRole('heading', { name: 'For You' })).toBeVisible();
    expect(screen.getByText('Drama · Thriller')).toBeVisible();
    expect(screen.getByText('Alegerea dramatica')).toBeVisible();
    expect(screen.getByText('Up Next fixture')).toBeVisible();
    expect(screen.getByRole('heading', { name: 'Popular Movies' })).toBeVisible();
    expect(screen.getByText('Popular Movie')).toBeVisible();
    expect(screen.getByRole('heading', { name: 'Popular Shows' })).toBeVisible();
    expect(screen.getByText('Popular Show')).toBeVisible();
  });

  it('renders the because-you-watched shelf when present', () => {
    mocks.useDiscovery.mockReturnValue({
      data: {
        recommendations: [],
        personalized: false,
        recommendation_basis: [],
        popular_movies: [],
        popular_shows: [],
        because_you_watched: {
          seed_tmdb_id: 27205,
          seed_media_type: 'movie',
          seed_title: 'Inception',
          results: [{ id: 155, media_type: 'movie', title: 'The Dark Knight' }],
        },
      },
      isLoading: false,
      isError: false,
      isFetching: false,
      refetch: mocks.refetchDiscovery,
    });

    render(<MemoryRouter><Dashboard /></MemoryRouter>);

    expect(
      screen.getByRole('heading', { name: 'Because you watched Inception' }),
    ).toBeVisible();
    expect(screen.getByText('The Dark Knight')).toBeVisible();
  });

  it('renders cold start and retries a failed discovery request', async () => {
    const user = userEvent.setup();
    mocks.useDiscovery.mockReturnValueOnce({
      data: undefined,
      isLoading: false,
      isError: true,
      isFetching: false,
      refetch: mocks.refetchDiscovery,
    });
    const { rerender } = render(<MemoryRouter><Dashboard /></MemoryRouter>);

    await user.click(screen.getByRole('button', { name: 'Retry recommendations' }));
    expect(mocks.refetchDiscovery).toHaveBeenCalledOnce();

    mocks.useDiscovery.mockReturnValue({
      data: {
        recommendations: [],
        personalized: false,
        recommendation_basis: [],
        popular_movies: [],
        popular_shows: [],
      },
      isLoading: false,
      isError: false,
      isFetching: false,
      refetch: mocks.refetchDiscovery,
    });
    rerender(<MemoryRouter><Dashboard /></MemoryRouter>);

    expect(screen.getByRole('heading', { name: 'Recommended' })).toBeVisible();
    expect(screen.getByText('No recommendations yet')).toBeVisible();
  });
});
