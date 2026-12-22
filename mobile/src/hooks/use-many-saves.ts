import { useQueryClient } from '@tanstack/react-query';
import { useFocusEffect } from 'expo-router';
import { useCallback, useRef } from 'react';

import { invalidateTrackingState } from '@/hooks/use-tracking';

/** For panels that save many small answers in a row. What depends on the library
 *  is refreshed once, when the panel goes away or its tab is left, not after
 *  every tap. */
export function useManySaves() {
  const queryClient = useQueryClient();
  const saves = useRef<Promise<unknown>[]>([]);
  const refresh = useCallback(() => {
    const pending = saves.current;
    saves.current = [];
    if (pending.length > 0) {
      void Promise.allSettled(pending).then(() => invalidateTrackingState(queryClient));
    }
  }, [queryClient]);
  useFocusEffect(useCallback(() => refresh, [refresh]));
  const saving = useCallback(<T,>(save: Promise<T>) => {
    saves.current.push(save);
    return save;
  }, []);
  return { saving, refresh };
}
