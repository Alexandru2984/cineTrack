import { router } from 'expo-router';
import { Pressable, StyleSheet, View } from 'react-native';

import { AppText } from '@/components/app-text';
import { UserAvatar } from '@/components/user-avatar';
import { spacing } from '@/constants/theme';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { displayName, isHiddenIdentity } from '@/lib/hidden-identity';
import type { MessagePeer } from '@/types';

/** Who a conversation is with, above the thread.
 *
 *  Links to the profile, except for an account that has blocked this one: the
 *  server names that by a handle, and there is no profile to open. */
export function ThreadPeerHeader({ peer }: { peer: MessagePeer }) {
  const theme = useTheme();
  const t = useT();

  if (isHiddenIdentity(peer)) {
    return (
      <View style={[styles.header, { borderBottomColor: theme.border }]}>
        <UserAvatar uri={null} size={42} />
        <AppText variant="section" numberOfLines={1} muted style={styles.name}>
          {displayName(peer, t)}
        </AppText>
      </View>
    );
  }

  return (
    <Pressable
      accessibilityRole="link"
      accessibilityLabel={t('social.openProfileAria', { username: peer.username })}
      onPress={() =>
        router.push({ pathname: '/profile/[username]', params: { username: peer.username } })
      }
      style={({ pressed }) => [
        styles.header,
        { borderBottomColor: theme.border, opacity: pressed ? 0.72 : 1 },
      ]}
    >
      <UserAvatar uri={peer.avatar_url} size={42} />
      <AppText variant="section" numberOfLines={1} style={styles.name}>
        {peer.username}
      </AppText>
    </Pressable>
  );
}

const styles = StyleSheet.create({
  header: {
    minHeight: 62,
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.md,
    borderBottomWidth: StyleSheet.hairlineWidth,
    paddingHorizontal: spacing.lg,
  },
  name: { flex: 1 },
});
