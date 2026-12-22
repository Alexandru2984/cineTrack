import { fireEvent, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';

import { RecapStory } from '@/components/recap/RecapStory';
import type { WrappedStats } from '@/types';

const title = (tmdb_id: number, name: string) => ({
  tmdb_id,
  media_type: 'tv',
  title: name,
  poster_path: null,
  count: 10 - tmdb_id,
});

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
  top_genres: [{ genre: 'Drama', count: 9 }],
  top_shows: [title(1, 'Andor'), title(2, 'Severance'), title(3, 'The Bear')],
  monthly: [],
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

const QUIET: WrappedStats = {
  ...FULL,
  top_genres: [],
  top_shows: [title(1, 'Andor')],
  busiest_day: null,
  peak_weekday: null,
  peak_hour: null,
  longest_streak: 1,
  language_count: 1,
};

function show(recap: WrappedStats, onClose = vi.fn()) {
  render(
    <RecapStory recap={recap} heading="Your year" finale={<button>Share</button>} onClose={onClose} />,
  );
  return onClose;
}

describe('RecapStory', () => {
  it('tells the whole year, one slide at a time, and ends on what to do next', async () => {
    const user = userEvent.setup();
    show(FULL);
    expect(screen.getByText('1 of 10')).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Back' })).toBeDisabled();

    const seen: string[] = [];
    for (let slide = 1; slide < 10; slide += 1) {
      await user.click(screen.getByRole('button', { name: 'Next' }));
      seen.push(screen.getByRole('dialog').textContent ?? '');
    }
    const story = seen.join(' ');
    for (const said of ['Andor', 'Drama', 'June 6', 'Night owl', 'Japanese', 'Shows finished: 3']) {
      expect(story).toContain(said);
    }
    expect(screen.getByRole('button', { name: 'Share' })).toBeInTheDocument();
    expect(screen.getByRole('button', { name: 'Next' })).toBeDisabled();
  });

  it('skips what a quiet year has nothing to say about', () => {
    show(QUIET);
    expect(screen.getByText('1 of 4')).toBeInTheDocument();
  });

  it('moves by arrow keys and by swipes, but not by a tap that wavers', () => {
    show(FULL);
    const dialog = screen.getByRole('dialog');
    const swipe = (from: number, to: number) => {
      fireEvent.touchStart(dialog, { touches: [{ clientX: from }] });
      fireEvent.touchEnd(dialog, { changedTouches: [{ clientX: to }] });
    };
    fireEvent.keyDown(document, { key: 'ArrowRight' });
    expect(screen.getByText('2 of 10')).toBeInTheDocument();
    swipe(300, 100);
    expect(screen.getByText('3 of 10')).toBeInTheDocument();
    swipe(100, 300);
    fireEvent.keyDown(document, { key: 'ArrowLeft' });
    expect(screen.getByText('1 of 10')).toBeInTheDocument();
    swipe(100, 80);
    expect(screen.getByText('1 of 10')).toBeInTheDocument();
  });

  it('goes on with a tap, and back with one on the left', () => {
    show(FULL);
    fireEvent.click(screen.getByText('Your year'), { clientX: window.innerWidth - 10 });
    expect(screen.getByText('2 of 10')).toBeInTheDocument();
    fireEvent.click(screen.getByText('hours'), { clientX: 10 });
    expect(screen.getByText('1 of 10')).toBeInTheDocument();
  });

  it('closes from its button', async () => {
    const onClose = show(FULL);
    await userEvent.click(screen.getByRole('button', { name: 'Close recap' }));
    expect(onClose).toHaveBeenCalledOnce();
  });
});
