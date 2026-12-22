import { act, fireEvent, render, screen } from '@testing-library/react-native';

import { QuietTitles } from '@/components/quiet-titles';
import { answerQuiet, takeBackQuiet, useQuietTitles } from '@/hooks/use-tracking';
import type { QuietItem } from '@/types';

const mockRefresh = jest.fn();

jest.mock('@/hooks/use-t', () => ({
  useT: () => (key: string, params?: Record<string, unknown>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));
jest.mock('@/hooks/use-many-saves', () => ({
  useManySaves: () => ({ saving: (save: unknown) => save, refresh: mockRefresh }),
}));
jest.mock('@/hooks/use-tracking', () => ({
  answerQuiet: jest.fn(),
  takeBackQuiet: jest.fn(),
  useQuietTitles: jest.fn(),
}));
jest.mock('@/lib/http', () => ({ getErrorMessage: (_: unknown, fallback: string) => fallback }));
jest.mock('@/components/poster', () => ({ Poster: () => null }));
jest.mock('expo-router', () => ({ router: { push: jest.fn() } }));
jest.mock('lucide-react-native', () => ({
  ChevronDown: () => null,
  ChevronUp: () => null,
  Wind: () => null,
}));

jest.setTimeout(30_000);

const item = (id: number): QuietItem => ({
  id: `entry-${id}`,
  tmdb_id: id,
  media_type: 'tv',
  title: `Show ${id}`,
  poster_path: null,
  added_at: '2020-01-01T00:00:00Z',
  last_watched_at: new Date(Date.now() - 100 * 86_400_000).toISOString(),
  season_number: 2,
  episode_number: 4,
});

const refetch = jest.fn();
const answer = (items: QuietItem[], total = items.length) =>
  jest.mocked(useQuietTitles).mockReturnValue({
    data: { total, items },
    isFetching: false,
    refetch,
  } as unknown as ReturnType<typeof useQuietTitles>);
const press = async (name: string) => {
  await act(async () => {
    fireEvent.press(screen.getByRole('button', { name }));
  });
};

beforeEach(() => {
  jest.clearAllMocks();
  answer([item(1), item(2)]);
  jest.mocked(answerQuiet).mockResolvedValue(undefined);
  jest.mocked(takeBackQuiet).mockResolvedValue(undefined);
});

it('is not there when nothing was left alone', async () => {
  answer([]);
  await render(<QuietTitles />);
  expect(screen.queryByRole('button')).toBeNull();
});

it('asks about one title at a time and refreshes once at the end', async () => {
  await render(<QuietTitles />);
  expect(screen.getByText('quiet.hint:{"count":2}')).toBeTruthy();
  await press('quiet.title');
  expect(screen.getByText('Show 1')).toBeTruthy();
  expect(screen.queryByText('Show 2')).toBeNull();
  expect(screen.getByText('quiet.next:{"episode":"S02E04"}')).toBeTruthy();

  await press('quiet.on_hold');
  expect(answerQuiet).toHaveBeenLastCalledWith('entry-1', 'on_hold');
  expect(screen.getByText('Show 2')).toBeTruthy();
  expect(mockRefresh).not.toHaveBeenCalled();
  await press('quiet.dropped');
  expect(answerQuiet).toHaveBeenLastCalledWith('entry-2', 'dropped');
  expect(screen.getByText('quiet.finished')).toBeTruthy();
  expect(mockRefresh).toHaveBeenCalled();
});

it('asks for the next few when these run out', async () => {
  answer([item(1)], 30);
  await render(<QuietTitles />);
  await press('quiet.title');
  expect(refetch).not.toHaveBeenCalled();
  await press('quiet.keep');
  expect(refetch).toHaveBeenCalled();
});

it('takes an answer back, and asks again when one could not be saved', async () => {
  await render(<QuietTitles />);
  await press('quiet.title');
  await press('quiet.dropped');
  await press('quiet.undo');
  expect(takeBackQuiet).toHaveBeenCalledWith('entry-1', 'dropped');
  expect(screen.getByText('Show 1')).toBeTruthy();

  jest.mocked(answerQuiet).mockRejectedValue(new Error('offline'));
  await press('quiet.keep');
  expect(screen.getByText('quiet.saveError')).toBeTruthy();
  expect(screen.getByText('Show 1')).toBeTruthy();
});
