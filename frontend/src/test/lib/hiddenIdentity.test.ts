import { describe, expect, it } from 'vitest';

import { displayName, isHiddenIdentity } from '@/lib/hiddenIdentity';

const t = (key: string) => key;

describe('naming an account the server will not name', () => {
  it('shows a username as it is', () => {
    expect(displayName({ username: 'alice' }, t)).toBe('alice');
    expect(isHiddenIdentity({ username: 'alice', identity_hidden: false })).toBe(false);
  });

  it('never shows the handle of an account that blocked the viewer', () => {
    const hidden = { username: '~00000000-0000-4000-8000-000000000001', identity_hidden: true };
    expect(displayName(hidden, t)).toBe('common.unavailableAccount');
  });

  it('recognises the handle even from a server that does not send the flag', () => {
    expect(isHiddenIdentity({ username: '~00000000-0000-4000-8000-000000000001' })).toBe(true);
  });
});
