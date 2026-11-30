import { fireEvent, render, screen } from '@testing-library/react-native';

import { BlockedUsersCard } from '@/components/blocked-users-card';

const mockUnblock = jest.fn();

jest.mock('lucide-react-native', () => ({ ShieldOff: () => null }));
jest.mock('@/hooks/use-t', () => ({ useT: () => (key: string) => key }));
jest.mock('@/components/user-avatar', () => ({ UserAvatar: () => null }));
jest.mock('@/hooks/use-community-safety', () => ({
  useBlockedUsers: () => ({
    data: {
      pages: [
        [
          {
            id: '00000000-0000-4000-8000-000000000002',
            username: 'blocked_member',
            avatar_url: null,
            blocked_at: '2026-07-30T00:00:00Z',
          },
          {
            // Blocked back by this account: named by its handle, not its name.
            id: '00000000-0000-4000-8000-000000000003',
            username: '~00000000-0000-4000-8000-000000000003',
            identity_hidden: true,
            avatar_url: null,
            blocked_at: '2026-07-31T00:00:00Z',
          },
        ],
      ],
    },
    isLoading: false,
    isError: false,
    error: null,
    hasNextPage: false,
    isFetchingNextPage: false,
    fetchNextPage: jest.fn(),
    refetch: jest.fn(),
  }),
  useUnblockUser: () => ({ mutate: mockUnblock, isPending: false, variables: undefined }),
}));

describe('the blocked accounts list', () => {
  beforeEach(() => mockUnblock.mockReset());

  it('shows an account that blocked back as unavailable, never by its handle', async () => {
    await render(<BlockedUsersCard />);

    expect(screen.getByText('blocked_member')).toBeTruthy();
    expect(screen.getByText('common.unavailableAccount')).toBeTruthy();
    expect(screen.queryByText(/^~/)).toBeNull();
  });

  it('still unblocks it, by the handle the server gave', async () => {
    await render(<BlockedUsersCard />);

    const buttons = screen.getAllByText('safety.unblock');
    await fireEvent.press(buttons[1]);
    expect(mockUnblock).toHaveBeenCalledWith('~00000000-0000-4000-8000-000000000003');
  });
});
