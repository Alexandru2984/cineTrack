/** How to name an account the server will not name.
 *
 *  An account that has blocked the viewer reaches them as a `~` handle in
 *  place of its username: the conversation stays, the identity does not. The
 *  handle still routes — threads, blocking and unblocking accept it — but it
 *  is not something to show anybody. */
export function isHiddenIdentity(user: { username: string; identity_hidden?: boolean }): boolean {
  return Boolean(user.identity_hidden) || user.username.startsWith('~');
}

/** The name to show for `user`: the username, or the translated placeholder. */
export function displayName(
  user: { username: string; identity_hidden?: boolean },
  t: (key: string) => string,
): string {
  return isHiddenIdentity(user) ? t('common.unavailableAccount') : user.username;
}
