import {
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from '@tanstack/react-query';

import api from '@/lib/api';
import { loadPin } from '@/lib/crypto/pins';
import { fetchPeerKeys } from '@/lib/crypto/session';
import { comparePeerKeys } from '@/lib/crypto/trust';
import { encryptionKeys } from '@/hooks/useEncryption';
import { useAuthStore } from '@/store/auth';
import { useEncryptionStore } from '@/store/encryption';
import type {
  DirectMessage,
  MessageConversation,
  MessageSummary,
  MessageThread,
  PeerPublicKeys,
} from '@/types';

// Kept as a safety net rather than removed. The event stream is the primary
// signal now, but SSE is the kind of thing a corporate proxy or a captive
// portal quietly breaks, and a client that only listens would then look
// permanently up to date while showing nothing new. A slow poll makes that
// failure a delay instead of silence.
const EVENT_STREAM_FALLBACK_MS = 120_000;

const CONVERSATION_PAGE_SIZE = 30;
const THREAD_PAGE_SIZE = 50;

interface MessageCursor {
  before: string;
  beforeId: string;
}

export const messageKeys = {
  all: ['messages'] as const,
  summary: ['messages', 'summary'] as const,
  conversations: ['messages', 'conversations'] as const,
  thread: (username: string) => ['messages', 'thread', username.toLowerCase()] as const,
};

export function useMessageSummary(enabled = true) {
  return useQuery<MessageSummary>({
    queryKey: messageKeys.summary,
    queryFn: async () => {
      const response = await api.get<MessageSummary>('/messages/summary');
      return response.data;
    },
    enabled,
    refetchInterval: EVENT_STREAM_FALLBACK_MS,
  });
}

export function useMessageConversations(enabled = true) {
  return useInfiniteQuery({
    queryKey: messageKeys.conversations,
    queryFn: async ({ pageParam }) => {
      const response = await api.get<MessageConversation[]>('/messages', {
        params: { page: pageParam, limit: CONVERSATION_PAGE_SIZE },
      });
      return response.data;
    },
    initialPageParam: 1,
    getNextPageParam: (lastPage, pages) =>
      lastPage.length === CONVERSATION_PAGE_SIZE ? pages.length + 1 : undefined,
    enabled,
    refetchInterval: EVENT_STREAM_FALLBACK_MS,
  });
}

export function useMessageThread(username: string) {
  return useInfiniteQuery({
    queryKey: messageKeys.thread(username),
    queryFn: async ({ pageParam }) => {
      const cursor = pageParam as MessageCursor | null;
      const response = await api.get<MessageThread>(
        `/messages/${encodeURIComponent(username)}`,
        {
          params: {
            limit: THREAD_PAGE_SIZE,
            ...(cursor && { before: cursor.before, before_id: cursor.beforeId }),
          },
        },
      );
      return response.data;
    },
    initialPageParam: null as MessageCursor | null,
    getNextPageParam: (lastPage) => {
      const firstMessage = lastPage.messages[0];
      if (lastPage.messages.length < THREAD_PAGE_SIZE || !firstMessage) return undefined;
      return { before: firstMessage.created_at, beforeId: firstMessage.id };
    },
    enabled: Boolean(username),
    refetchInterval: EVENT_STREAM_FALLBACK_MS,
  });
}

export class EncryptionRequiredError extends Error {
  constructor() {
    super('encryption-required');
    this.name = 'EncryptionRequiredError';
  }
}

/** The recipient's keys did not come back, and this device has reason to
 *  believe they exist. Sending anyway would put plain text on the wire to
 *  someone the conversation is encrypted with. */
export class EncryptionDowngradeError extends Error {
  constructor() {
    super('encryption-downgrade');
    this.name = 'EncryptionDowngradeError';
  }
}

/** The recipient's key is not the one this device remembers for them, and
 *  nobody here has accepted the new one. The warning above the thread says so;
 *  this is what makes it more than a warning. */
export class PeerKeyChangedError extends Error {
  constructor() {
    super('peer-key-changed');
    this.name = 'PeerKeyChangedError';
  }
}

/** Refuse to seal to a key this device has not accepted.
 *
 *  A swapped key is the one attack the server can mount on encrypted messages,
 *  and the first message after the swap is the one it wants. The banner asks
 *  the member to compare or accept; until they do, sending would hand that
 *  message to whoever holds the new key. First contact passes: there is
 *  nothing earlier to compare with, and the thread pins it. */
async function refuseUnacceptedKey(
  ownUserId: string,
  peer: PeerPublicKeys,
  fingerprintOf: (exchangeHex: string, signingHex: string) => string,
): Promise<void> {
  const current = fingerprintOf(peer.exchange_public_key, peer.signing_public_key);
  if (comparePeerKeys(await loadPin(ownUserId, peer.user_id), current) === 'changed') {
    throw new PeerKeyChangedError();
  }
}

export function useSendMessage() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({
      username,
      body,
      clientNonce,
      peerId,
      expectEncrypted = false,
    }: {
      username: string;
      body: string;
      clientNonce: string;
      /** The thread's account id, for looking up what this device pinned. */
      peerId?: string;
      /** Whether this conversation already holds encrypted messages. */
      expectEncrypted?: boolean;
    }) => {
      // Whether to encrypt is decided by whether the recipient can decrypt,
      // which is a fact about the directory rather than a preference. The
      // server re-derives the same rule, so a client that guessed wrong is
      // refused rather than quietly downgraded.
      const peer = await queryClient.fetchQuery({
        queryKey: encryptionKeys.peer(username),
        queryFn: () => fetchPeerKeys(username),
        staleTime: 5 * 60 * 1000,
      });
      const identity = useEncryptionStore.getState().identity;

      if (peer && !identity) {
        // The recipient expects encryption and this device cannot provide it.
        // Sending in the clear would be refused by the server anyway, and
        // saying so here explains what to do about it.
        throw new EncryptionRequiredError();
      }

      // The signature names the sending account as well as the peer's, so a
      // device that has not loaded its own account yet cannot sign.
      const senderId = useAuthStore.getState().user?.id;

      // No keys from the directory is the answer for someone who never set
      // encryption up — and also the answer a server that wanted to read the
      // next message would give. Keys are never deleted, only replaced, so a
      // contact this device has pinned a key for, or a thread that already
      // holds encrypted messages, cannot legitimately have none. Refuse rather
      // than fall back to plain text.
      if (!peer) {
        const pinned = Boolean(
          senderId && peerId && (await loadPin(senderId, peerId)),
        );
        if (expectEncrypted || pinned) throw new EncryptionDowngradeError();
      }
      if (peer && identity && !senderId) {
        throw new Error('The signed-in account is not loaded yet; try again.');
      }

      let payload: object = { body, client_nonce: clientNonce };
      if (peer && identity && senderId) {
        // Imported here rather than at the top of the file: the navbar pulls
        // this module in for the unread badge, and the primitives are a third
        // of a megabyte that a reader who never sends a message should not
        // download.
        const [{ sealMessage }, { peerFingerprint }] = await Promise.all([
          import('@/lib/crypto/messages'),
          import('@/lib/crypto/core'),
        ]);
        await refuseUnacceptedKey(senderId, peer, peerFingerprint);
        payload = {
          ...sealMessage(body, peer, identity, clientNonce, senderId),
          client_nonce: clientNonce,
        };
      }

      const response = await api.post<DirectMessage>(
        `/messages/${encodeURIComponent(username)}`,
        payload,
      );
      return response.data;
    },
    onError: (_error, variables) => {
      // Whatever the directory said is what this send was decided on, and a
      // failed send is the moment to ask again rather than keep that answer
      // for another five minutes.
      void queryClient.invalidateQueries({ queryKey: encryptionKeys.peer(variables.username) });
    },
    onSuccess: (_message, variables) => {
      void queryClient.invalidateQueries({ queryKey: messageKeys.thread(variables.username) });
      void queryClient.invalidateQueries({ queryKey: messageKeys.conversations });
      void queryClient.invalidateQueries({ queryKey: messageKeys.summary });
    },
  });
}

export function useMarkMessageThreadRead() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async ({ username, throughId }: { username: string; throughId: string }) => {
      await api.post(`/messages/${encodeURIComponent(username)}/read`, {
        through_id: throughId,
      });
    },
    onSuccess: (_response, variables) => {
      void queryClient.invalidateQueries({ queryKey: messageKeys.thread(variables.username) });
      void queryClient.invalidateQueries({ queryKey: messageKeys.conversations });
      void queryClient.invalidateQueries({ queryKey: messageKeys.summary });
    },
  });
}
