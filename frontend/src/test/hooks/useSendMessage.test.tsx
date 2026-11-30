import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { renderHook, waitFor } from '@testing-library/react';
import { AxiosError, AxiosHeaders, type InternalAxiosRequestConfig } from 'axios';
import type { ReactNode } from 'react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { EncryptionDowngradeError, PeerKeyChangedError, useSendMessage } from '@/hooks/useMessages';
import { fingerprint, generateIdentity, toHex } from '@/lib/crypto/core';
import { forgetPins, savePin } from '@/lib/crypto/pins';
import { pinFor } from '@/lib/crypto/trust';
import { useAuthStore } from '@/store/auth';
import { useEncryptionStore } from '@/store/encryption';
import type { PeerPublicKeys } from '@/types';

const get = vi.fn();
const post = vi.fn();

vi.mock('@/lib/api', () => ({
  default: {
    get: (...args: unknown[]) => get(...args),
    post: (...args: unknown[]) => post(...args),
  },
  getApiErrorMessage: (_error: unknown, fallback: string) => fallback,
}));

// Real UUIDs: a sealed message signs over both account ids.
const ME = '00000000-0000-4000-8000-000000000001';
const ALICE = '00000000-0000-4000-8000-000000000002';

/** What axios rejects with when the server answers `status`. */
function httpError(status: number): AxiosError {
  const config = { headers: new AxiosHeaders() } as InternalAxiosRequestConfig;
  return new AxiosError(`Request failed with status code ${status}`, 'ERR_BAD_RESPONSE', config, null, {
    status,
    statusText: '',
    data: { message: 'unavailable' },
    headers: {},
    config,
  });
}

function wrapper(client: QueryClient) {
  return ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
}

function renderSend() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  });
  return renderHook(() => useSendMessage(), { wrapper: wrapper(client) });
}

// The recipient's keys decide whether a message is sealed. Every one of these
// is a way for that lookup to come back empty-handed, and the property under
// test is the same each time: nothing in plain text leaves the device unless
// the directory said, with a 404, that there are no keys — and this device has
// no reason to doubt it.
describe('sending when the recipient’s keys do not come back', () => {
  beforeEach(async () => {
    get.mockReset();
    post.mockReset();
    post.mockResolvedValue({ data: { id: 'sent-1' } });
    await forgetPins(ME);
    useAuthStore.setState({ user: { id: ME } as never });
  });

  it('does not send when the key directory fails, rather than reading it as “no keys”', async () => {
    get.mockRejectedValue(httpError(503));
    const { result } = renderSend();

    result.current.mutate({ username: 'alice', body: 'secret', clientNonce: 'n-1' });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(post).not.toHaveBeenCalled();
  });

  it('refuses plain text to a contact this device has pinned a key for', async () => {
    await savePin(ME, ALICE, pinFor('a'.repeat(64), 'alice'));
    get.mockRejectedValue(httpError(404));
    const { result } = renderSend();

    result.current.mutate({
      username: 'alice',
      body: 'secret',
      clientNonce: 'n-2',
      peerId: ALICE,
    });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.error).toBeInstanceOf(EncryptionDowngradeError);
    expect(post).not.toHaveBeenCalled();
  });

  it('refuses plain text in a thread that already holds encrypted messages', async () => {
    get.mockRejectedValue(httpError(404));
    const { result } = renderSend();

    result.current.mutate({
      username: 'alice',
      body: 'secret',
      clientNonce: 'n-3',
      peerId: ALICE,
      expectEncrypted: true,
    });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.error).toBeInstanceOf(EncryptionDowngradeError);
    expect(post).not.toHaveBeenCalled();
  });

  it('still writes in plain text to somebody who never set encryption up', async () => {
    get.mockRejectedValue(httpError(404));
    const { result } = renderSend();

    result.current.mutate({
      username: 'alice',
      body: 'hello',
      clientNonce: 'n-4',
      peerId: ALICE,
    });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(post).toHaveBeenCalledWith('/messages/alice', { body: 'hello', client_nonce: 'n-4' });
  });
});

/** A directory entry for Alice's keys, consistent with itself. */
function directoryEntry(keys: ReturnType<typeof generateIdentity>): PeerPublicKeys {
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
  const me = generateIdentity();
  const aliceBefore = generateIdentity();
  const aliceNow = generateIdentity();

  beforeEach(async () => {
    get.mockReset();
    post.mockReset();
    post.mockResolvedValue({ data: { id: 'sent-1' } });
    await forgetPins(ME);
    useAuthStore.setState({ user: { id: ME } as never });
    useEncryptionStore.getState().setIdentity(me, fingerprint(me.exchangePublicKey, me.signingPublicKey));
    get.mockResolvedValue({ data: directoryEntry(aliceNow) });
  });

  it('does not seal to a key this device has not accepted', async () => {
    await savePin(ME, ALICE, pinFor(fingerprint(aliceBefore.exchangePublicKey, aliceBefore.signingPublicKey), 'alice'));
    const { result } = renderSend();

    result.current.mutate({ username: 'alice', body: 'secret', clientNonce: crypto.randomUUID(), peerId: ALICE });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(result.current.error).toBeInstanceOf(PeerKeyChangedError);
    expect(post).not.toHaveBeenCalled();
  });

  it('seals once the new key is accepted', async () => {
    // What the banner's “accept” stores.
    await savePin(ME, ALICE, pinFor(fingerprint(aliceNow.exchangePublicKey, aliceNow.signingPublicKey), 'alice'));
    const { result } = renderSend();

    result.current.mutate({ username: 'alice', body: 'secret', clientNonce: crypto.randomUUID(), peerId: ALICE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    const [, payload] = post.mock.calls[0];
    expect(payload).not.toHaveProperty('body');
    expect(payload).toHaveProperty('ciphertext');
  });

  it('seals on first contact, when there is nothing earlier to compare with', async () => {
    const { result } = renderSend();

    result.current.mutate({ username: 'alice', body: 'hello', clientNonce: crypto.randomUUID(), peerId: ALICE });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(post.mock.calls[0][1]).toHaveProperty('ciphertext');
  });
});
