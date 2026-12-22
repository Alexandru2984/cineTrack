import { Share2 } from 'lucide-react-native';
import { ActivityIndicator, Pressable, Share, StyleSheet, Switch, View } from 'react-native';

import { AppText } from '@/components/app-text';
import { radius, spacing } from '@/constants/theme';
import { useRecapShare, useSetRecapShare, useShareRecapCard } from '@/hooks/use-recap';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { API_ORIGIN } from '@/lib/config';

/** Sends the year's picture to another app. White, so it reads on the story. */
export function ShareRecapImage({ year }: { year: number }) {
  const t = useT();
  const card = useShareRecapCard(year);
  return (
    <View style={styles.image}>
      <Pressable
        accessibilityRole="button"
        disabled={card.isPending}
        onPress={() => card.mutate()}
        style={({ pressed }) => [styles.imageButton, { opacity: pressed || card.isPending ? 0.75 : 1 }]}
      >
        {card.isPending ? (
          <ActivityIndicator color="#2E1065" />
        ) : (
          <Share2 color="#2E1065" size={18} />
        )}
        <AppText variant="label" style={styles.imageLabel}>
          {card.isPending ? t('recap.preparingImage') : t('recap.shareImage')}
        </AppText>
      </Pressable>
      {card.isError ? (
        <AppText accessibilityRole="alert" variant="caption" style={styles.imageError}>
          {t('recap.imageError')}
        </AppText>
      ) : null}
    </View>
  );
}

/** Everything the member can do with their finished recap: send the picture, or
 *  switch on a public link and send that. */
export function RecapSharePanel({ year }: { year: number }) {
  const theme = useTheme();
  const t = useT();
  const share = useRecapShare(year);
  const setShare = useSetRecapShare(year);
  const link = share.data;

  const send = () => {
    if (!link) return;
    const url = `${API_ORIGIN}/recap/${link.id}`;
    void Share.share({ message: url, url });
  };

  return (
    <View style={[styles.panel, { backgroundColor: theme.elevated, borderColor: theme.border }]}>
      <View style={styles.copy}>
        <AppText variant="section">{t('recap.shareTitle')}</AppText>
        <AppText variant="caption" muted>
          {t('recap.shareImageHint')}
        </AppText>
      </View>
      <ShareRecapImage year={year} />

      <View style={[styles.row, styles.link, { borderTopColor: theme.border }]}>
        <View style={styles.rowCopy}>
          <AppText variant="label">{t('recap.linkTitle')}</AppText>
          <AppText variant="caption" muted>
            {t('recap.linkHint')}
          </AppText>
        </View>
        <Switch
          accessibilityLabel={t('recap.linkTitle')}
          value={Boolean(link)}
          disabled={share.isPending || share.isError || setShare.isPending}
          onValueChange={(on) => setShare.mutate(on ? { show_username: false } : null)}
          trackColor={{ true: theme.primary }}
        />
      </View>
      {link ? (
        <>
          <View style={styles.row}>
            <AppText style={styles.rowCopy}>{t('recap.linkName')}</AppText>
            <Switch
              accessibilityLabel={t('recap.linkName')}
              value={link.show_username}
              disabled={setShare.isPending}
              onValueChange={(on) => setShare.mutate({ show_username: on })}
              trackColor={{ true: theme.primary }}
            />
          </View>
          <Pressable
            accessibilityRole="button"
            onPress={send}
            style={({ pressed }) => [
              styles.sendButton,
              { borderColor: theme.border, opacity: pressed ? 0.7 : 1 },
            ]}
          >
            <Share2 color={theme.text} size={18} />
            <AppText variant="label">{t('recap.shareLink')}</AppText>
          </Pressable>
        </>
      ) : null}
      {setShare.isError || share.isError ? (
        <AppText accessibilityRole="alert" variant="caption" style={{ color: theme.danger }}>
          {t('recap.linkError')}
        </AppText>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  image: {
    alignItems: 'flex-start',
    gap: spacing.sm,
  },
  imageButton: {
    minHeight: 46,
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.sm,
    borderRadius: 23,
    borderWidth: StyleSheet.hairlineWidth,
    borderColor: '#D4D4D8',
    paddingHorizontal: spacing.xl,
    backgroundColor: '#FFFFFF',
  },
  imageLabel: {
    color: '#2E1065',
  },
  imageError: {
    color: '#F87171',
  },
  panel: {
    gap: spacing.lg,
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: radius.lg,
    padding: spacing.lg,
  },
  copy: {
    gap: spacing.xs,
  },
  row: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.md,
  },
  link: {
    borderTopWidth: StyleSheet.hairlineWidth,
    paddingTop: spacing.lg,
  },
  rowCopy: {
    flex: 1,
    minWidth: 0,
    gap: spacing.xs,
  },
  sendButton: {
    minHeight: 46,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: spacing.sm,
    borderWidth: 1,
    borderRadius: radius.md,
  },
});
