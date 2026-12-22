import { fireEvent, render, screen } from '@testing-library/react-native';
import { router } from 'expo-router';

import { Tonight } from '@/components/tonight';
import { useDismissRecommendation, useTonight, useWatchProviders } from '@/hooks/use-media';
import type { TonightPick } from '@/types';

jest.mock('@/hooks/use-t', () => ({
  useT: () => (key: string, params?: Record<string, unknown>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));
jest.mock('@/hooks/use-media', () => ({
  useDismissRecommendation: jest.fn(),
  useTonight: jest.fn(),
  useWatchProviders: jest.fn(),
}));
jest.mock('@/lib/http', () => ({ getErrorMessage: (_: unknown, fallback: string) => fallback }));
jest.mock('@/components/poster', () => ({
  Poster: () => null,
  imageUrl: (path: string | null) => path,
}));
jest.mock('expo-image', () => {
  const { View } = jest.requireActual('react-native');
  return { Image: View };
});
jest.mock('expo-router', () => ({ router: { push: jest.fn() } }));
// The icon package ships ES modules only; an icon is nothing these tests read.
jest.mock('lucide-react-native', () => ({
  ChevronDown: () => null,
  ChevronUp: () => null,
  Popcorn: () => null,
  RefreshCw: () => null,
  X: () => null,
}));

// The first render pulls ScrollView through Babel, which can pass Jest's 5 s
// default on a cold cache.
jest.setTimeout(30_000);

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

const dismiss = jest.fn();
const refetch = jest.fn();
const answer = (picks: TonightPick[], extra = {}) =>
  jest.mocked(useTonight).mockReturnValue({
    data: { picks, genres: [{ key: 'anime', name: 'Anime', count: 2 }], has_services: true },
    isError: false,
    isPlaceholderData: false,
    refetch,
    ...extra,
  } as unknown as ReturnType<typeof useTonight>);
const titles = () => screen.queryAllByText(/^Title \d$/).map((title) => title.props.children);
const press = (name: string | RegExp) => fireEvent.press(screen.getByRole('button', { name }));

async function open() {
  await render(<Tonight />);
  await press('tonight.title');
}

beforeEach(() => {
  jest.clearAllMocks();
  answer([1, 2, 3, 4, 5].map((id) => pick(id)));
  jest
    .mocked(useDismissRecommendation)
    .mockReturnValue({ mutate: dismiss, isError: false } as unknown as ReturnType<
      typeof useDismissRecommendation
    >);
  jest.mocked(useWatchProviders).mockReturnValue({
    data: { region: 'RO', link: null, stream: [], rent: [], buy: [] },
  } as unknown as ReturnType<typeof useWatchProviders>);
});

it('asks for nothing until it is pressed, then shows three and the others', async () => {
  await render(<Tonight />);
  expect(useTonight).not.toHaveBeenCalled();

  await press('tonight.title');
  expect(titles()).toEqual(['Title 1', 'Title 2', 'Title 3']);
  await press('tonight.others');
  expect(titles()).toEqual(['Title 4', 'Title 5']);
  await press('tonight.others');
  expect(titles()).toEqual(['Title 1', 'Title 2', 'Title 3']);
});

it('narrows by time and genre, and lets go of a genre', async () => {
  await open();
  await press('tonight.time_tv');
  await press('Anime');
  expect(useTonight).toHaveBeenLastCalledWith('tv', 'anime', undefined);
  await press('Anime');
  expect(useTonight).toHaveBeenLastCalledWith('tv', undefined, undefined);
});

it('says why each one is there and where to watch it', async () => {
  answer([
    pick(1, { reason: { kind: 'taste', genres: ['Anime', 'Adventure'] } }),
    pick(2, { reason: { kind: 'well_rated' } }),
    pick(3, {
      media_type: 'tv',
      reason: { kind: 'next_episode' },
      next_episode: {
        season_number: 2,
        episode_number: 5,
        last_watched_at: new Date(Date.now() - 3 * 86_400_000).toISOString(),
      },
    }),
  ]);
  jest.mocked(useWatchProviders).mockReturnValue({
    data: {
      region: 'RO',
      link: null,
      stream: [],
      rent: [{ provider_id: 2, name: 'Apple TV', logo_path: '/a.png' }],
      buy: [{ provider_id: 2, name: 'Apple TV', logo_path: '/a.png' }],
    },
  } as unknown as ReturnType<typeof useWatchProviders>);
  await open();

  expect(screen.getByText('tonight.whyTaste:{"genres":"Anime, Adventure"}')).toBeTruthy();
  expect(screen.getByText('tonight.whyRated:{"rating":"8.1"}')).toBeTruthy();
  expect(screen.getByText(/tonight.whyNext:.*upNext.daysAgo/)).toBeTruthy();
  expect(screen.getByText('S02E05 · 1h 45m · 2019')).toBeTruthy();
  // Once per title, though it is both for rent and for sale.
  expect(screen.getAllByLabelText('Apple TV')).toHaveLength(3);

  await press('mediaCard.open:{"title":"Title 3"}');
  expect(router.push).toHaveBeenCalledWith({
    pathname: '/media/[id]',
    params: { id: '3', type: 'tv' },
  });
});

it('puts the next one in place of a dismissed title, and takes it back', async () => {
  await open();
  await press('home.notInterestedFor:{"title":"Title 2"}');
  expect(dismiss).toHaveBeenLastCalledWith(
    { tmdb_id: 2, media_type: 'movie', restore: false },
    expect.anything(),
  );
  expect(titles()).toEqual(['Title 1', 'Title 3', 'Title 4']);

  await press('tonight.undo');
  expect(dismiss).toHaveBeenLastCalledWith(
    { tmdb_id: 2, media_type: 'movie', restore: true },
    expect.anything(),
  );
  expect(titles()).toEqual(['Title 1', 'Title 2', 'Title 3']);
});

it('tells an empty list from filters that match nothing', async () => {
  answer([]);
  await open();
  expect(screen.getByText('tonight.none')).toBeTruthy();
  await press('tonight.time_movie');
  expect(screen.getByText('tonight.noneFiltered')).toBeTruthy();
  await press('tonight.clearFilters');
  expect(useTonight).toHaveBeenLastCalledWith(undefined, undefined, undefined);
});

it('can be retried after a failure', async () => {
  answer([], { data: undefined, isError: true });
  await open();
  expect(screen.getByText('tonight.error')).toBeTruthy();
  await press(/tryAgain|retry/i);
  expect(refetch).toHaveBeenCalled();
});

it('says which of their own services a title is on, and does not look further', async () => {
  answer([pick(1, { services: [{ provider_id: 8, name: 'Netflix', logo_path: null }] })]);
  await open();
  expect(screen.getByText('tonight.haveOn')).toBeTruthy();
  expect(screen.getByText('Netflix')).toBeTruthy();
  expect(useWatchProviders).not.toHaveBeenCalled();
  expect(screen.queryByText('tonight.pickServices')).toBeNull();
});

it('offers to pick services to those who have not', async () => {
  answer([pick(1)], { data: { picks: [pick(1)], genres: [], has_services: false } });
  await open();
  await fireEvent.press(screen.getByText('tonight.pickServices'));
  expect(router.push).toHaveBeenCalledWith('/settings');
});

it('looks for something for two, starting from the friend it was opened for', async () => {
  answer([], {
    data: {
      picks: [
        pick(1, { reason: { kind: 'on_both' } }),
        pick(2, {
          reason: { kind: 'on_both' },
          next_episode: {
            season_number: 2,
            episode_number: 3,
            last_watched_at: '2026-01-01T00:00:00Z',
          },
        }),
        pick(3, { reason: { kind: 'new_to_friend' } }),
      ],
      genres: [],
      has_services: true,
      friends: ['mihai'],
    },
  });
  await render(<Tonight startWith="ana" />);
  expect(useTonight).toHaveBeenLastCalledWith(undefined, undefined, 'ana');
  expect(screen.getByText('tonight.whyBoth')).toBeTruthy();
  expect(screen.getByText('tonight.whySamePlace')).toBeTruthy();
  expect(screen.getByText('tonight.whyNewToFriend:{"name":"ana"}')).toBeTruthy();

  await press('tonight.time_movie');
  await press('tonight.with:{"name":"mihai"}');
  expect(useTonight).toHaveBeenLastCalledWith(undefined, undefined, 'mihai');
  await press('tonight.alone');
  expect(useTonight).toHaveBeenLastCalledWith(undefined, undefined, undefined);
});
