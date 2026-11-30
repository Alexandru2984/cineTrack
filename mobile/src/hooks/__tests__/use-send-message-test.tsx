import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { renderHook, waitFor } from '@testing-library/react-native';
import type { ReactNode } from 'react';

import { EncryptionDowngradeError, PeerKeyChangedError, useSendMessage } from '@/hooks/use-messages';
import { fingerprint, generateIdentity, toHex, type IdentityKeyPair } from '@/lib/crypto/core';
import { pinFor } from '@/lib/crypto/trust';
import { ApiError } from '@/lib/http';
import type { PeerPublicKeys } from '@/types';

// Real UUIDs: a sealed message signs over both account ids.
const ME = '00000000-0000-4000-8000-000000000001';
const ALICE = '00000000-0000-4000-8000-000000000002';

const mockApiRequest = jest.fn();
const mockLoadPin = jest.fn();
let mockIdentity: IdentityKeyPair | null = null;

jest.mock('@/lib/api', () => ({
  apiRequest: (...args: unknown[]) => mockApiRequest(...args),
}));
jest.mock('@/lib/crypto/pins', () => ({
  loadPin: (...args: unknown[]) => mockLoadPin(...args),
}));
jest.mock('@/store/auth', () => ({
  useAuthStore: { getState: () => ({ user: { id: '00000000-0000-4000-8000-000000000001' } }) },
}));
jest.mock('@/store/encryption', () => ({
  useEncryptionStore: { getState: () => ({ identity: mockIdentity }) },
}));

function wrapper(client: QueryClient) {
  return function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  };
}

async function renderSend() {
  // gcTime 0 stops React Query scheduling a cleanup timer that outlives the
  // test and leaves Jest waiting on an open handle.
  const client = new QueryClient({
    defaultOptions: {
      queries: { retry: false, gcTime: 0 },
      mutations: { retry: false, gcTime: 0 },
    },
  });
  return renderHook(() => useSendMessage(), { wrapper: wrapper(client) });
}

/** The directory answers `status` for the recipient's keys; a send succeeds. */
function directoryAnswers(status: number) {
  mockApiRequest.mockImplementation((path: string) => {
    if (path.startsWith('/encryption/keys/')) {
      return Promise.reject(new ApiError('unavailable', status));
    }
    return Promise.resolve({ id: 'sent-1' });
  });
}

function sends() {
  return mockApiRequest.mock.calls.filter(([path]) => String(path).startsWith('/messages/'));
}

// Nothing leaves the phone in plain text unless the directory said, with a
// 404, that the recipient has no keys — and this phone has no reason to doubt
// it.
describe('sending when the recipient’s keys do not come back', () => {
  beforeEach(() => {
    mockApiRequest.mockReset();
    mockLoadPin.mockReset();
    mockLoadPin.mockResolvedValue(null);
    mockIdentity = null;
  });

  it('does not send when the key directory fails, rather than reading it as “no keys”', async () => {
    directoryAnswers(503);
    const { result } = await renderSend();

    result.current.mutate({ username: 'alice', body: 'secret', clientNonce: 'n-1' });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(sends()).toHaveLength(0);
  });

  it('refuses plain text to a contact this phone has pinned a key for', async () => {
    directoryAnswers(404);
    mockLoadPin.mockResolvedValue({ fingerprint: 'a'.repeat(64), username: 'alice', pinnedAt: '' });
    const { result } = await renderSend();

    result.current.mutate({ username: 'alice', body: 'secret', clientNonce: 'n-2', peerId: ALICE });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.error).toBeInstanceOf(EncryptionDowngradeError);
    expect(mockLoadPin).toHaveBeenCalledWith(ME, ALICE);
    expect(sends()).toHaveLength(0);
  });

  it('refuses plain text in a thread that already holds encrypted messages', async () => {
    directoryAnswers(404);
    const { result } = await renderSend();

    result.current.mutate({
      username: 'alice',
      body: 'secret',
      clientNonce: 'n-3',
      peerId: ALICE,
      expectEncrypted: true,
    });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.error).toBeInstanceOf(EncryptionDowngradeError);
    expect(sends()).toHaveLength(0);
  });

  it('still writes in plain text to somebody who never set encryption up', async () => {
    directoryAnswers(404);
    const { result } = await renderSend();

    result.current.mutate({ username: 'alice', body: 'hello', clientNonce: 'n-4', peerId: ALICE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(sends()).toEqual([
      ['/messages/alice', { method: 'POST', body: { body: 'hello', client_nonce: 'n-4' } }],
    ]);
  });
});

/** A directory entry for Alice's keys, consistent with itself. */
function directoryEntry(keys: IdentityKeyPair): PeerPublicKeys {
  return {
    user_id: ALICE,
    username: 'alice',
    exchange_public_key: toHex(keys.exchangePublicKey),
    signing_public_key: toHex(keys.signingPublicKey),
    key_fingerprint: fingerprint(keys.exchangePublicKey, keys.signingPublicKey),
    generation: 1,
    updated_at: new Date().toISOString(),
  };
}

// The banner over the thread says a contact's key changed. Without this, the
// send button ignored it, and the first message after a swapped key — the one
// a server that swapped it is waiting for — went to the new key anyway.
describe('sending after the recipient’s key changed', () => {
  const aliceBefore = generateIdentity();
  const aliceNow = generateIdentity();
  const pinOf = (keys: IdentityKeyPair) =>
    pinFor(fingerprint(keys.exchangePublicKey, keys.signingPublicKey), 'alice');

  beforeEach(() => {
    mockApiRequest.mockReset();
    mockLoadPin.mockReset();
    mockLoadPin.mockResolvedValue(null);
    mockIdentity = generateIdentity();
    mockApiRequest.mockImplementation((path: string) =>
      Promise.resolve(path.startsWith('/encryption/keys/') ? directoryEntry(aliceNow) : { id: 'sent-1' }),
    );
  });

  it('does not seal to a key this phone has not accepted', async () => {
    mockLoadPin.mockResolvedValue(pinOf(aliceBefore));
    const { result } = await renderSend();

    result.current.mutate({ username: 'alice', body: 'secret', clientNonce: crypto.randomUUID(), peerId: ALICE });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.error).toBeInstanceOf(PeerKeyChangedError);
    expect(sends()).toHaveLength(0);
  });

  it('seals once the new key is accepted', async () => {
    mockLoadPin.mockResolvedValue(pinOf(aliceNow));
    const { result } = await renderSend();

    result.current.mutate({ username: 'alice', body: 'secret', clientNonce: crypto.randomUUID(), peerId: ALICE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    const [[, request]] = sends();
    expect(request.body).not.toHaveProperty('body');
    expect(request.body).toHaveProperty('ciphertext');
  });

  it('seals on first contact, when there is nothing earlier to compare with', async () => {
    const { result } = await renderSend();

    result.current.mutate({ username: 'alice', body: 'hello', clientNonce: crypto.randomUUID(), peerId: ALICE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(sends()[0][1].body).toHaveProperty('ciphertext');
  });
});
