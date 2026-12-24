import { fireEvent, render, screen, within } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it } from 'vitest';

import app from '@/App.tsx?raw';
import { NewsCard } from '@/components/NewsCard';
import { NEWS } from '@/lib/news';
import WhatsNewPage from '@/pages/WhatsNew';
import { useAuthStore } from '@/store/auth';
import { useLocaleStore } from '@/store/locale';
import { LATEST_NEWS, useNews, useNewsStore } from '@/store/news';
import type { User } from '@/types';

const joined = (created_at: string) =>
  useAuthStore.setState({ user: { username: 'gina', created_at } as User });

function Announcements() {
  const news = useNews();
  return (
    <>
      {news.unread && <span>sign</span>}
      {news.card && <NewsCard />}
    </>
  );
}

const show = (element: React.ReactNode) => render(<MemoryRouter>{element}</MemoryRouter>);

beforeEach(async () => {
  localStorage.clear();
  useNewsStore.setState({ opened: '', hidden: '' });
  await useLocaleStore.getState().setLocale('en');
  joined('2026-03-01T10:00:00Z');
});

describe('what there is to announce', () => {
  it('is announced to who was here before it', () => {
    show(<Announcements />);

    expect(screen.getByText('sign')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: "See what's new" })).toHaveAttribute(
      'href',
      '/whats-new',
    );
  });

  it('is not announced to an account made since, or to nobody', () => {
    joined(`${LATEST_NEWS}T08:00:00Z`);
    const { unmount } = show(<Announcements />);
    expect(screen.queryByText('sign')).not.toBeInTheDocument();
    unmount();

    useAuthStore.setState({ user: null });
    show(<Announcements />);
    expect(screen.queryByText('sign')).not.toBeInTheDocument();
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
  });

  it('keeps the sign in the menu when only the card is closed', () => {
    show(<Announcements />);
    fireEvent.click(screen.getByRole('button', { name: 'Hide this' }));

    expect(screen.queryByRole('link')).not.toBeInTheDocument();
    expect(screen.getByText('sign')).toBeInTheDocument();
    expect(localStorage.getItem('vazute-news-hidden')).toBe(LATEST_NEWS);
  });

  it('ends with the page being opened, until the next one', () => {
    show(<WhatsNewPage />).unmount();
    expect(localStorage.getItem('vazute-news-opened')).toBe(LATEST_NEWS);

    const { unmount } = show(<Announcements />);
    expect(screen.queryByText('sign')).not.toBeInTheDocument();
    unmount();

    useNewsStore.setState({ opened: '2026-11-01', hidden: '2026-11-01' });
    show(<Announcements />);
    expect(screen.getByText('sign')).toBeInTheDocument();
    expect(screen.getByRole('link')).toBeInTheDocument();
  });
});

describe('the page', () => {
  it('lists each release with a way to try each feature', () => {
    show(<WhatsNewPage />);

    const release = screen.getByRole('region', { name: '22 December 2026' });
    expect(
      within(release).getByRole('link', {
        name: 'Try it: Import from Letterboxd, IMDb, and MyAnimeList',
      }),
    ).toHaveAttribute('href', '/settings#import');
    expect(within(release).getByText(/paused series no longer/)).toBeInTheDocument();
    expect(screen.getByRole('region', { name: '20 December 2026' })).toBeInTheDocument();
  });

  it('is in Romanian for who reads Romanian', async () => {
    await useLocaleStore.getState().setLocale('ro');
    show(<WhatsNewPage />);

    expect(screen.getByRole('heading', { level: 1, name: 'Ce e nou' })).toBeInTheDocument();
    expect(screen.getByRole('region', { name: '22 decembrie 2026' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Încearcă: Ce văd diseară?' })).toHaveAttribute(
      'href',
      '/',
    );
  });
});

describe('the list', () => {
  it('is newest first, and what is announced is on it', () => {
    const dates = NEWS.map((release) => release.date);
    expect(dates).toEqual([...dates].sort().reverse());
    expect(NEWS.find((release) => release.features)?.date).toBe(LATEST_NEWS);
  });

  it('sends every button to a page the app has', () => {
    for (const { to } of NEWS.flatMap((release) => release.features ?? [])) {
      expect(app).toContain(`path="${to.split('#')[0]}"`);
    }
  });
});
