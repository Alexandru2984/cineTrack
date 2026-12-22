import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';
import WrappedPage from '@/pages/Wrapped';
import type { WrappedStats } from '@/types';

const mocks = vi.hoisted(() => ({
  result: {} as { data?: WrappedStats; isLoading: boolean; isError: boolean },
}));

vi.mock('@/hooks/useStats', () => ({
  useWrapped: () => mocks.result,
}));
vi.mock('@/components/recap/RecapSharePanel', () => ({
  RecapSharePanel: () => <div>share panel</div>,
}));
vi.mock('@/components/recap/RecapImageButton', () => ({
  RecapImageButton: () => <div>share image</div>,
}));

const FULL: WrappedStats = {
  year: 2026,
  total_watches: 42,
  movies_watched: 12,
  episodes_watched: 30,
  distinct_titles: 18,
  total_hours: 61.5,
  longest_streak: 7,
  first_watch: '2026-01-03',
  last_watch: '2026-07-18',
  top_genres: [
    { genre: 'Drama', count: 9 },
    { genre: 'Comedy', count: 4 },
  ],
  top_shows: [
    { tmdb_id: 1399, media_type: 'tv', title: 'Game of Thrones', poster_path: '/got.jpg', count: 20 },
  ],
  monthly: Array.from({ length: 12 }, (_, i) => ({ month: i + 1, count: i === 5 ? 10 : 1 })),
  busiest_day: { date: '2026-06-06', count: 8, hours: 6.5 },
  peak_weekday: 6,
  peak_hour: 22,
  shows_completed: 3,
  language_count: 2,
  languages: [
    { code: 'en', count: 12 },
    { code: 'ja', count: 6 },
  ],
  backfilled_watches: 0,
};

describe('WrappedPage', () => {
  beforeEach(() => vi.clearAllMocks());

  it('renders the recap headline stats and top title', () => {
    mocks.result = { data: FULL, isLoading: false, isError: false };
    render(
      <MemoryRouter>
        <WrappedPage />
      </MemoryRouter>,
    );

    expect(screen.getByRole('heading', { name: '2026' })).toBeInTheDocument();
    expect(screen.getByText('Titles watched')).toBeInTheDocument();
    expect(screen.getByText('18')).toBeInTheDocument(); // distinct titles
    expect(screen.getByText('Most watched')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: /Game of Thrones/ })).toHaveAttribute(
      'href',
      '/media/1399?type=tv',
    );
    expect(screen.getByText('Drama')).toBeInTheDocument();
  });

  it('shows an empty state when there is no history for the year', () => {
    mocks.result = {
      data: { ...FULL, total_watches: 0, top_shows: [], top_genres: [] },
      isLoading: false,
      isError: false,
    };
    render(
      <MemoryRouter>
        <WrappedPage />
      </MemoryRouter>,
    );
    expect(screen.getByText(/No watch history/i)).toBeInTheDocument();
  });

  it('plays the story and comes back to the page', async () => {
    const user = userEvent.setup();
    mocks.result = { data: FULL, isLoading: false, isError: false };
    render(
      <MemoryRouter>
        <WrappedPage />
      </MemoryRouter>,
    );

    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    await user.click(screen.getByRole('button', { name: 'Play your recap' }));
    expect(screen.getByRole('dialog', { name: '2026 recap' })).toBeInTheDocument();
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
  });

  it('says what was left out, and why, instead of calling the year empty', () => {
    mocks.result = {
      data: { ...FULL, backfilled_watches: 300 },
      isLoading: false,
      isError: false,
    };
    const { unmount } = render(
      <MemoryRouter>
        <WrappedPage />
      </MemoryRouter>,
    );
    expect(screen.getByText(/Left out: 300 plays/)).toBeInTheDocument();
    unmount();

    mocks.result = {
      data: { ...FULL, total_watches: 0, backfilled_watches: 300 },
      isLoading: false,
      isError: false,
    };
    render(
      <MemoryRouter>
        <WrappedPage />
      </MemoryRouter>,
    );
    expect(screen.getByText(/looks like old history added in bulk/)).toBeInTheDocument();
    expect(screen.queryByText('share panel')).not.toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Play your recap' })).not.toBeInTheDocument();
  });
});
