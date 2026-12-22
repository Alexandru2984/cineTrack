import { router } from 'expo-router';
import * as SecureStore from 'expo-secure-store';
import { X } from 'lucide-react-native';
import { useEffect, useState } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';

import { AppText } from '@/components/app-text';
import { radius, spacing } from '@/constants/theme';
import { useT } from '@/hooks/use-t';
import { isRecapSeason, recapYear } from '@/lib/recap';

const dismissedKey = (year: number) => `vazute.recap-banner.${year}`;

/** Says the year's recap is there, while the year is ending. */
export function RecapBanner() {
  const t = useT();
  const year = recapYear();
  // Hidden until the stored answer is known, so a dismissed one never flashes.
  const [visible, setVisible] = useState(false);

  useEffect(() => {
    if (!isRecapSeason()) return;
    let current = true;
    void SecureStore.getItemAsync(dismissedKey(year))
      .catch(() => null)
      .then((dismissed) => {
        if (current) setVisible(dismissed === null);
      });
    return () => {
      current = false;
    };
  }, [year]);

  if (!visible) return null;

  return (
    <View style={styles.banner}>
      <Pressable
        accessibilityRole="button"
        onPress={() => router.push('/wrapped')}
        style={({ pressed }) => [styles.copy, { opacity: pressed ? 0.75 : 1 }]}
      >
        <AppText variant="section" style={styles.text}>
          {t('recap.bannerTitle', { year })}
        </AppText>
        <AppText variant="caption" style={styles.text}>
          {t('recap.bannerBody')}
        </AppText>
        <AppText variant="label" style={styles.text}>
          {t('recap.bannerOpen')} ›
        </AppText>
      </Pressable>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('recap.bannerDismiss')}
        onPress={() => {
          setVisible(false);
          void SecureStore.setItemAsync(dismissedKey(year), '1').catch(() => undefined);
        }}
        style={styles.dismiss}
      >
        <X color="#FFFFFF" size={20} />
      </Pressable>
    </View>
  );
}

const styles = StyleSheet.create({
  banner: {
    flexDirection: 'row',
    alignItems: 'flex-start',
    borderRadius: radius.lg,
    backgroundColor: '#6D28D9',
    padding: spacing.lg,
  },
  copy: { flex: 1, gap: spacing.xs },
  text: { color: '#FFFFFF' },
  dismiss: { width: 44, height: 44, alignItems: 'center', justifyContent: 'center' },
});
