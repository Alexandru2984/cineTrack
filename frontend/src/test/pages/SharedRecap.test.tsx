import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { AxiosError, type AxiosResponse } from 'axios';
import { MemoryRouter, Route, Routes } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import SharedRecapPage from '@/pages/SharedRecap';
import type { SharedRecap } from '@/types';

const mocks = vi.hoisted(() => ({
  result: {} as Record<string, unknown>,
  authenticated: false,
}));

vi.mock('@/hooks/useRecap', () => ({ useSharedRecap: () => mocks.result }));
vi.mock('@/store/auth', () => ({
  useAuthStore: (select: (state: unknown) => unknown) =>
    select({ isAuthenticated: () => mocks.authenticated }),
}));

const SHARED: SharedRecap = {
  username: null,
  recap: {
    year: 2026,
    total_watches: 3,
    movies_watched: 3,
    episodes_watched: 0,
    distinct_titles: 3,
    total_hours: 6,
    longest_streak: 1,
    first_watch: '2026-01-03',
    last_watch: '2026-07-18',
    top_genres: [],
    top_shows: [],
    monthly: [],
    busiest_day: null,
    peak_weekday: null,
    peak_hour: null,
    shows_completed: 0,
    language_count: 1,
    languages: [],
    backfilled_watches: 0,
  },
};

const show = () =>
  render(
    <MemoryRouter initialEntries={['/recap/abc']}>
      <Routes>
        <Route path="/recap/:id" element={<SharedRecapPage />} />
      </Routes>
    </MemoryRouter>,
  );

describe('SharedRecapPage', () => {
  beforeEach(() => {
    mocks.authenticated = false;
    mocks.result = { data: SHARED, isPending: false, error: null, refetch: vi.fn() };
  });

  it('opens on the story and sends a visitor to sign up from its last slide', async () => {
    const user = userEvent.setup();
    show();
    const story = screen.getByRole('dialog');
    expect(within(story).getByText('A year in film and TV')).toBeInTheDocument();
    await user.keyboard('{ArrowRight}{ArrowRight}');
    expect(within(story).getByRole('link', { name: 'Create an account' })).toHaveAttribute(
      'href',
      '/register',
    );

    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog')).not.toBeInTheDocument();
    expect(screen.getByRole('heading', { name: '2026' })).toBeInTheDocument();
  });

  it('names its owner only when the link does', () => {
    mocks.result = { ...mocks.result, data: { ...SHARED, username: 'ana' } };
    show();
    expect(screen.getAllByText("ana's year in film and TV").length).toBeGreaterThan(0);
  });

  it('sends a member to their own recap instead', () => {
    mocks.authenticated = true;
    show();
    expect(screen.getByRole('link', { name: 'See your recap' })).toHaveAttribute('href', '/wrapped');
  });

  it('is kept out of search indexes only while it is open', () => {
    const { unmount } = show();
    expect(document.head.querySelector('meta[name="robots"]')).toHaveAttribute('content', 'noindex');
    unmount();
    expect(document.head.querySelector('meta[name="robots"]')).toBeNull();
  });

  it('tells a link that was switched off from a server that is down', () => {
    const failure = (status: number) =>
      new AxiosError('failed', undefined, undefined, undefined, { status } as AxiosResponse);
    mocks.result = { ...mocks.result, data: undefined, error: failure(404) };
    const { unmount } = show();
    expect(screen.getByText('The link was turned off or never existed.')).toBeInTheDocument();
    unmount();

    mocks.result = { ...mocks.result, error: failure(503) };
    show();
    expect(screen.getByRole('button', { name: /try again/i })).toBeInTheDocument();
  });
});
