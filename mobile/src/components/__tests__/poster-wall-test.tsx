import { act, fireEvent, render, screen } from '@testing-library/react-native';

import { PosterWall } from '@/components/poster-wall';
import { useWellKnown } from '@/hooks/use-media';
import { markTitle, unmarkTitle } from '@/hooks/use-tracking';

jest.mock('@/hooks/use-t', () => ({
  useT: () => (key: string, params?: Record<string, unknown>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));
jest.mock('@/hooks/use-media', () => ({ useWellKnown: jest.fn() }));
jest.mock('@/hooks/use-many-saves', () => ({
  useManySaves: () => ({ saving: (save: unknown) => save, refresh: jest.fn() }),
}));
jest.mock('@/hooks/use-tracking', () => ({
  markTitle: jest.fn(),
  unmarkTitle: jest.fn(),
}));
jest.mock('@/lib/http', () => ({ getErrorMessage: (_: unknown, fallback: string) => fallback }));
jest.mock('@/components/poster', () => ({ imageUrl: (path: string | null) => path }));
jest.mock('expo-image', () => {
  const { View } = jest.requireActual('react-native');
  return { Image: View };
});
jest.mock('lucide-react-native', () => ({
  Bookmark: () => null,
  Check: () => null,
  ChevronDown: () => null,
  ChevronUp: () => null,
  Sparkles: () => null,
}));

jest.setTimeout(30_000);

const onDone = jest.fn();
const press = async (name: string) => {
  await act(async () => {
    fireEvent.press(screen.getByRole('button', { name }));
  });
};

beforeEach(() => {
  jest.clearAllMocks();
  jest.mocked(useWellKnown).mockReturnValue({
    data: Array.from({ length: 26 }, (_, index) => ({
      id: index + 1,
      media_type: index % 2 ? 'tv' : 'movie',
      title: `Title ${index + 1}`,
      poster_path: '/p.jpg',
    })),
    isError: false,
  } as unknown as ReturnType<typeof useWellKnown>);
  jest
    .mocked(markTitle)
    .mockImplementation(async (target) => ({ id: `entry-${target.tmdb_id}` }) as never);
  jest.mocked(unmarkTitle).mockResolvedValue(undefined as never);
});

it('asks for nothing until it is opened', async () => {
  await render(<PosterWall startOpen={false} onDone={onDone} />);
  expect(useWellKnown).not.toHaveBeenCalled();
  await press('wall.title');
  expect(screen.getByRole('button', { name: 'Title 1' })).toBeTruthy();
});

it('marks what is tapped, by the chosen meaning, and closes when done', async () => {
  await render(<PosterWall startOpen onDone={onDone} />);
  await press('Title 1');
  expect(markTitle).toHaveBeenCalledWith({ tmdb_id: 1, media_type: 'movie' }, 'seen');
  await press('wall.want');
  await press('Title 2');
  expect(markTitle).toHaveBeenLastCalledWith({ tmdb_id: 2, media_type: 'tv' }, 'want');
  expect(screen.getByRole('button', { name: 'Title 1, wall.marked_seen' })).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Title 2, wall.marked_want' })).toBeTruthy();

  await press('wall.done');
  expect(screen.queryByRole('button', { name: /^Title/ })).toBeNull();
  expect(onDone).toHaveBeenCalled();
});

it('takes a wrong tap back', async () => {
  await render(<PosterWall startOpen onDone={onDone} />);
  await press('Title 1');
  await press('Title 1, wall.marked_seen');
  expect(unmarkTitle).toHaveBeenCalledWith('entry-1');
  expect(screen.getByRole('button', { name: 'Title 1' })).toBeTruthy();
});

it('unmarks what could not be saved and says which', async () => {
  jest.mocked(markTitle).mockRejectedValue(new Error('offline'));
  await render(<PosterWall startOpen onDone={onDone} />);
  await press('Title 1');
  expect(screen.getByText('wall.saveError:{"title":"Title 1"}')).toBeTruthy();
  expect(screen.getByRole('button', { name: 'Title 1' })).toBeTruthy();
});

it('shows the rest when asked', async () => {
  await render(<PosterWall startOpen onDone={onDone} />);
  expect(screen.queryByRole('button', { name: 'Title 25' })).toBeNull();
  await press('wall.more');
  expect(screen.getByRole('button', { name: 'Title 26' })).toBeTruthy();
});
