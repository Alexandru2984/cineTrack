import { fireEvent, render, screen } from '@testing-library/react-native';

import { TitleRating } from '@/components/title-rating';
import { useUpdateTracking } from '@/hooks/use-tracking';

jest.mock('@/hooks/use-t', () => ({
  useT: () => (key: string, params?: Record<string, unknown>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));
jest.mock('@/hooks/use-tracking', () => ({ useUpdateTracking: jest.fn() }));
jest.mock('@/lib/http', () => ({ getErrorMessage: (_: unknown, fallback: string) => fallback }));
// The icon package ships ES modules only; an icon is nothing these tests read.
jest.mock('lucide-react-native', () => ({ Star: () => null }));

const mutate = jest.fn();
const reset = jest.fn();
const updating = (state: object) =>
  jest.mocked(useUpdateTracking).mockReturnValue({
    mutate,
    reset,
    isPending: false,
    isError: false,
    ...state,
  } as unknown as ReturnType<typeof useUpdateTracking>);

beforeEach(() => {
  jest.clearAllMocks();
  updating({});
});

it('rates with one tap, and offers to clear only what was rated', async () => {
  const { rerender } = await render(<TitleRating trackingId="entry" rating={null} />);
  expect(screen.getByText('titleRating.label')).toBeTruthy();
  expect(screen.queryByText('feedback.clearRating')).toBeNull();
  await fireEvent.press(screen.getByLabelText('titleRating.give:{"rating":8}'));
  expect(mutate).toHaveBeenLastCalledWith({ id: 'entry', rating: 8 });

  await rerender(<TitleRating trackingId="entry" rating={8} />);
  expect(screen.getByText('titleRating.yours:{"rating":8}')).toBeTruthy();
  await fireEvent.press(screen.getByText('feedback.clearRating'));
  expect(mutate).toHaveBeenLastCalledWith({ id: 'entry', rating: null });
});

it('shows the tapped rating at once, and the saved one when it is refused', async () => {
  updating({ isPending: true, variables: { id: 'entry', rating: 9 } });
  const { rerender } = await render(<TitleRating trackingId="entry" rating={6} />);
  expect(screen.getByText('titleRating.yours:{"rating":9}')).toBeTruthy();

  updating({ isError: true, variables: { id: 'entry', rating: 9 } });
  await rerender(<TitleRating trackingId="entry" rating={6} />);
  expect(screen.getByText('titleRating.yours:{"rating":6}')).toBeTruthy();
  expect(screen.getByText('titleRating.error')).toBeTruthy();
});
