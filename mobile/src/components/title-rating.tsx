import { Star } from 'lucide-react-native';
import { useEffect } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';

import { AppText } from '@/components/app-text';
import { spacing } from '@/constants/theme';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { useUpdateTracking } from '@/hooks/use-tracking';
import { getErrorMessage } from '@/lib/http';

/** Ten stars for a title that has been seen. One tap rates it, and nothing
 *  happens to somebody who does not. */
export function TitleRating({
  trackingId,
  rating,
}: {
  trackingId: string;
  rating: number | null;
}) {
  const theme = useTheme();
  const t = useT();
  const update = useUpdateTracking();
  const { reset } = update;
  // What was just chosen, until the server's answer has been read back. From
  // then on the entry speaks for itself: it can be rated elsewhere too.
  useEffect(() => reset(), [rating, reset]);
  const shown =
    update.variables && !update.isError ? (update.variables.rating ?? null) : rating;
  const rate = (value: number | null) => update.mutate({ id: trackingId, rating: value });

  return (
    <View>
      <View style={styles.header}>
        <AppText variant="caption" muted>
          {shown === null ? t('titleRating.label') : t('titleRating.yours', { rating: shown })}
        </AppText>
        {shown !== null ? (
          <Pressable
            accessibilityRole="button"
            disabled={update.isPending}
            hitSlop={8}
            onPress={() => rate(null)}
          >
            <AppText variant="caption" style={{ color: theme.primary }}>
              {t('feedback.clearRating')}
            </AppText>
          </Pressable>
        ) : null}
      </View>
      <View style={styles.stars}>
        {Array.from({ length: 10 }, (_, index) => index + 1).map((value) => {
          const filled = shown !== null && value <= shown;
          return (
            <Pressable
              key={value}
              accessibilityRole="button"
              accessibilityLabel={t('titleRating.give', { rating: value })}
              accessibilityState={{ selected: shown === value }}
              disabled={update.isPending}
              onPress={() => rate(value)}
              style={styles.star}
            >
              <Star
                color={filled ? theme.warning : theme.mutedText}
                fill={filled ? theme.warning : 'transparent'}
                size={24}
              />
            </Pressable>
          );
        })}
      </View>
      {update.isError ? (
        <AppText accessibilityRole="alert" variant="caption" style={{ color: theme.danger }}>
          {getErrorMessage(update.error, t('titleRating.error'))}
        </AppText>
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  header: { minHeight: 32, flexDirection: 'row', alignItems: 'center', gap: spacing.md },
  stars: { flexDirection: 'row', maxWidth: 400, marginLeft: -spacing.xs },
  star: { flex: 1, height: 44, alignItems: 'center', justifyContent: 'center' },
});
