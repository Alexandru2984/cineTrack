import { create } from 'zustand';

import { useAuthStore } from '@/store/auth';

/** The date of the newest release announced on the home page. A release of
 *  fixes alone does not move it. */
export const LATEST_NEWS = '2026-12-22';

const OPENED = 'vazute-news-opened';
const HIDDEN = 'vazute-news-hidden';

function read(key: string): string {
  try {
    return localStorage.getItem(key) ?? '';
  } catch {
    return '';
  }
}

function remember(key: string) {
  try {
    localStorage.setItem(key, LATEST_NEWS);
  } catch {
    // Without storage it is remembered until the next visit.
  }
}

interface NewsState {
  /** The newest release whose page was opened, and whose card was closed. */
  opened: string;
  hidden: string;
  open: () => void;
  hideCard: () => void;
}

export const useNewsStore = create<NewsState>((set) => ({
  opened: read(OPENED),
  hidden: read(HIDDEN),
  open: () => {
    remember(OPENED);
    set({ opened: LATEST_NEWS });
  },
  hideCard: () => {
    remember(HIDDEN);
    set({ hidden: LATEST_NEWS });
  },
}));

/** What there is to announce to the signed-in member. Nothing to an account
 *  made since: everything is new to it. */
export function useNews(): { unread: boolean; card: boolean } {
  const joined = useAuthStore((state) => state.user?.created_at);
  const opened = useNewsStore((state) => state.opened);
  const hidden = useNewsStore((state) => state.hidden);
  const unread = Boolean(joined && joined.slice(0, 10) < LATEST_NEWS && opened < LATEST_NEWS);
  return { unread, card: unread && hidden < LATEST_NEWS };
}
