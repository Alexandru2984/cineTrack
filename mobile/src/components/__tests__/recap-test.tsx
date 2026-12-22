import { fireEvent, render, screen, waitFor } from '@testing-library/react-native';
import * as SecureStore from 'expo-secure-store';
import { Share } from 'react-native';

import { RecapBanner } from '@/components/recap-banner';
import { RecapSharePanel } from '@/components/recap-share';
import { RecapStory } from '@/components/recap-story';
import { useRecapShare, useSetRecapShare, useShareRecapCard } from '@/hooks/use-recap';
import type { WrappedStats } from '@/types';

jest.mock('@/hooks/use-t', () => ({
  useT: () => (key: string, params?: Record<string, unknown>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));
jest.mock('@/hooks/use-recap', () => ({
  useRecapShare: jest.fn(),
  useSetRecapShare: jest.fn(),
  useShareRecapCard: jest.fn(),
}));
jest.mock('@/lib/api', () => ({ apiRequest: jest.fn() }));
jest.mock('@/components/poster', () => ({ Poster: () => null }));
jest.mock('expo-router', () => ({ router: { push: jest.fn() } }));
jest.mock('expo-secure-store', () => ({ getItemAsync: jest.fn(), setItemAsync: jest.fn() }));
// The icon package ships ES modules only; an icon is nothing these tests read.
jest.mock('lucide-react-native', () => ({
  ChevronLeft: () => null,
  ChevronRight: () => null,
  Share2: () => null,
  X: () => null,
}));
jest.mock('react-native-safe-area-context', () => {
  const { View } = jest.requireActual('react-native');
  return { SafeAreaView: View };
});

// The first render pulls Modal, ScrollView and Switch through Babel, which can
// pass Jest's 5 s default on a cold cache.
jest.setTimeout(30_000);

const recap: WrappedStats = {
  year: 2026,
  total_watches: 12,
  movies_watched: 2,
  episodes_watched: 10,
  total_hours: 60,
  distinct_titles: 3,
  longest_streak: 4,
  first_watch: null,
  last_watch: null,
  top_genres: [{ genre: 'Drama', count: 7 }],
  top_shows: [1, 2, 3].map((id) => ({
    tmdb_id: id,
    media_type: 'tv' as const,
    title: `Show ${id}`,
    poster_path: null,
    count: 5 - id,
  })),
  monthly: [],
  busiest_day: { date: '2026-06-06', count: 8, hours: 6.5 },
  peak_weekday: 6,
  peak_hour: 22,
  shows_completed: 1,
  language_count: 2,
  languages: [{ code: 'en', count: 6 }],
  backfilled_watches: 0,
};

const progress = (current: number, total: number) =>
  `recap.progress:${JSON.stringify({ current, total })}`;

describe('RecapStory', () => {
  it('goes through every slide and ends on what the member can send', async () => {
    const onClose = jest.fn();
    await render(<RecapStory recap={recap} finale={null} onClose={onClose} />);
    expect(screen.getByText(progress(1, 10))).toBeTruthy();
    for (let slide = 1; slide < 10; slide += 1) {
      await fireEvent.press(screen.getByLabelText('recap.next'));
    }
    expect(screen.getByText(progress(10, 10))).toBeTruthy();
    expect(screen.getByText('recap.finaleLead:{"year":2026}')).toBeTruthy();
    await fireEvent.press(screen.getByLabelText('recap.close'));
    expect(onClose).toHaveBeenCalled();
  });

  it('leaves out what a year has nothing to say about', async () => {
    await render(
      <RecapStory
        recap={{
          ...recap,
          top_shows: [],
          top_genres: [],
          busiest_day: null,
          peak_hour: null,
          peak_weekday: null,
          language_count: 1,
          longest_streak: 1,
        }}
        finale={null}
        onClose={jest.fn()}
      />,
    );
    expect(screen.getByText(progress(1, 3))).toBeTruthy();
  });
});

describe('RecapSharePanel', () => {
  const change = jest.fn();
  const link = (data: unknown) => {
    jest.mocked(useRecapShare).mockReturnValue({ data } as ReturnType<typeof useRecapShare>);
    jest
      .mocked(useSetRecapShare)
      .mockReturnValue({ mutate: change } as unknown as ReturnType<typeof useSetRecapShare>);
    jest
      .mocked(useShareRecapCard)
      .mockReturnValue({ mutate: jest.fn() } as unknown as ReturnType<typeof useShareRecapCard>);
  };

  beforeEach(() => jest.clearAllMocks());

  it('has no link until asked for one, and then starts without a name', async () => {
    link(null);
    await render(<RecapSharePanel year={2026} />);
    expect(screen.queryByText('recap.shareLink')).toBeNull();
    await fireEvent(screen.getByLabelText('recap.linkTitle'), 'valueChange', true);
    expect(change).toHaveBeenCalledWith({ show_username: false });
  });

  it('sends the public address and switches the link off', async () => {
    const send = jest.spyOn(Share, 'share').mockResolvedValue({ action: 'sharedAction' });
    link({ id: 'abc', year: 2026, show_username: false });
    await render(<RecapSharePanel year={2026} />);
    await fireEvent.press(screen.getByText('recap.shareLink'));
    expect(send).toHaveBeenCalledWith(
      expect.objectContaining({ message: expect.stringMatching(/\/recap\/abc$/) }),
    );
    await fireEvent(screen.getByLabelText('recap.linkTitle'), 'valueChange', false);
    expect(change).toHaveBeenCalledWith(null);
  });
});

describe('RecapBanner', () => {
  beforeEach(() => {
    jest.useFakeTimers({ now: new Date(2026, 11, 22), doNotFake: ['setTimeout', 'setImmediate'] });
    jest.mocked(SecureStore.setItemAsync).mockResolvedValue();
  });
  afterEach(() => jest.useRealTimers());

  it('stays away once dismissed', async () => {
    jest.mocked(SecureStore.getItemAsync).mockResolvedValue(null);
    await render(<RecapBanner />);
    await waitFor(() => screen.getByText('recap.bannerTitle:{"year":2026}'));
    await fireEvent.press(screen.getByLabelText('recap.bannerDismiss'));
    expect(screen.queryByText('recap.bannerTitle:{"year":2026}')).toBeNull();
    expect(SecureStore.setItemAsync).toHaveBeenCalledWith('vazute.recap-banner.2026', '1');
  });
});
