import { useMutation } from '@tanstack/react-query';
import { ImageUp } from 'lucide-react-native';
import { View } from 'react-native';

import { AppButton } from '@/components/app-button';
import { AppText } from '@/components/app-text';
import { spacing } from '@/constants/theme';
import { usePreferredLanguage } from '@/hooks/use-media';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { shareCard } from '@/lib/share-card';
import { useLocaleStore } from '@/store/locale';

/** Sends a picture of one title or episode, with the member's own status and
 *  rating on it. */
export function TitleCardButton({
  path,
  type,
  name,
  compact = false,
}: {
  path: string;
  type?: 'movie' | 'tv';
  name: string;
  compact?: boolean;
}) {
  const theme = useTheme();
  const t = useT();
  const lang = useLocaleStore((state) => state.locale);
  const language = usePreferredLanguage();
  const card = useMutation({
    mutationFn: () => shareCard(`/media/${path}/card.png`, { type, lang, language }, name),
  });

  return (
    <View style={{ gap: spacing.xs }}>
      <AppButton
        label={t('recap.shareImage')}
        icon={<ImageUp color={compact ? theme.mutedText : theme.text} size={18} />}
        variant="secondary"
        compact={compact}
        loading={card.isPending}
        onPress={() => card.mutate()}
      />
      {card.isError ? (
        <AppText accessibilityRole="alert" variant="caption" style={{ color: theme.danger }}>
          {t('recap.imageError')}
        </AppText>
      ) : null}
    </View>
  );
}
