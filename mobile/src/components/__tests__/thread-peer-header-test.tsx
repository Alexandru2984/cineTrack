import { fireEvent, render, screen } from '@testing-library/react-native';

import { ThreadPeerHeader } from '@/components/thread-peer-header';

const mockPush = jest.fn();

jest.mock('expo-router', () => ({ router: { push: (...args: unknown[]) => mockPush(...args) } }));
jest.mock('@/hooks/use-t', () => ({
  useT: () => (key: string, params?: Record<string, string>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));
jest.mock('@/components/user-avatar', () => ({ UserAvatar: () => null }));

describe('the header above a conversation', () => {
  beforeEach(() => mockPush.mockReset());

  it('names the other account and opens its profile', async () => {
    await render(
      <ThreadPeerHeader peer={{ id: 'a', username: 'alice', avatar_url: null, identity_hidden: false }} />,
    );

    await fireEvent.press(screen.getByText('alice'));
    expect(mockPush).toHaveBeenCalledWith({
      pathname: '/profile/[username]',
      params: { username: 'alice' },
    });
  });

  it('shows an account that blocked this one as unavailable, with nothing to open', async () => {
    await render(
      <ThreadPeerHeader
        peer={{
          id: 'a',
          username: '~00000000-0000-4000-8000-000000000001',
          avatar_url: null,
          identity_hidden: true,
        }}
      />,
    );

    expect(screen.getByText('common.unavailableAccount')).toBeTruthy();
    expect(screen.queryByText(/~/)).toBeNull();
    expect(screen.queryByRole('link')).toBeNull();
    await fireEvent.press(screen.getByText('common.unavailableAccount'));
    expect(mockPush).not.toHaveBeenCalled();
  });
});
