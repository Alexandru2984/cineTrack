import { Image } from 'expo-image';
import { Bookmark, Check, ChevronDown, ChevronUp, Sparkles } from 'lucide-react-native';
import { useState } from 'react';
import { Pressable, StyleSheet, useWindowDimensions, View } from 'react-native';

import { AppButton } from '@/components/app-button';
import { AppText } from '@/components/app-text';
import { Chip } from '@/components/chip';
import { imageUrl } from '@/components/poster';
import { ErrorState, LoadingState } from '@/components/screen-state';
import { radius, spacing } from '@/constants/theme';
import { useManySaves } from '@/hooks/use-many-saves';
import { useWellKnown } from '@/hooks/use-media';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { markTitle, unmarkTitle } from '@/hooks/use-tracking';
import { getErrorMessage } from '@/lib/http';
import type { TmdbSearchResult } from '@/types';

const PAGE = 24;

type Mark = { as: 'seen' | 'want'; id?: string };

const keyOf = (title: TmdbSearchResult) => `${title.media_type}:${title.id}`;

function PosterTile({
  title,
  name,
  mark,
  onPress,
}: {
  title: TmdbSearchResult;
  name: string;
  mark?: Mark;
  onPress: () => void;
}) {
  const theme = useTheme();
  const t = useT();
  const Icon = mark?.as === 'want' ? Bookmark : Check;
  return (
    <Pressable
      accessibilityRole="button"
      accessibilityLabel={mark ? `${name}, ${t(`wall.marked_${mark.as}`)}` : name}
      accessibilityState={{ selected: mark !== undefined }}
      onPress={onPress}
      style={({ pressed }) => ({ opacity: pressed ? 0.75 : 1 })}
    >
      <View style={[styles.frame, { borderColor: mark ? theme.primary : 'transparent' }]}>
        <Image
          accessible={false}
          source={{ uri: imageUrl(title.poster_path, 'w185') ?? undefined }}
          style={[styles.poster, { backgroundColor: theme.surface, opacity: mark ? 0.5 : 1 }]}
        />
        {mark ? (
          <View style={styles.markLayer}>
            <View style={[styles.mark, { backgroundColor: theme.primary }]}>
              <Icon color="#FFFFFF" size={22} strokeWidth={3} />
            </View>
          </View>
        ) : null}
      </View>
      <AppText variant="caption" numberOfLines={1}>
        {name}
      </AppText>
    </Pressable>
  );
}

function Posters({ onDone }: { onDone: () => void }) {
  const theme = useTheme();
  const t = useT();
  const { width } = useWindowDimensions();
  const wall = useWellKnown();
  const { saving } = useManySaves();
  const [as, setAs] = useState<Mark['as']>('seen');
  const [marks, setMarks] = useState<Record<string, Mark>>({});
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const [shown, setShown] = useState(PAGE);
  const [error, setError] = useState<string>();

  const titles = wall.data ?? [];
  const count = Object.keys(marks).length;

  /** The mark is there at once; the answer only confirms it. */
  const tap = async (title: TmdbSearchResult, name: string) => {
    const key = keyOf(title);
    if (busy[key]) return;
    const before = marks[key];
    const put = (mark?: Mark) =>
      setMarks((all) => {
        const next = { ...all };
        if (mark) next[key] = mark;
        else delete next[key];
        return next;
      });
    setError(undefined);
    setBusy((all) => ({ ...all, [key]: true }));
    put(before ? undefined : { as });
    try {
      if (before?.id) {
        await saving(unmarkTitle(before.id));
      } else {
        const target = {
          tmdb_id: title.id,
          media_type: title.media_type === 'tv' ? ('tv' as const) : ('movie' as const),
        };
        put({ as, id: (await saving(markTitle(target, as))).id });
      }
    } catch (failure) {
      put(before);
      setError(getErrorMessage(failure, t('wall.saveError', { title: name })));
    } finally {
      setBusy((all) => ({ ...all, [key]: false }));
    }
  };

  if (wall.isError) {
    return (
      <ErrorState
        message={getErrorMessage(wall.error, t('wall.loadError'))}
        onRetry={() => void wall.refetch()}
      />
    );
  }
  if (!wall.data) return <LoadingState />;
  if (titles.length === 0) return <AppText muted>{t('wall.empty')}</AppText>;
  return (
    <View style={styles.panel}>
      <AppText variant="caption" muted>
        {t('wall.intro')}
      </AppText>
      <View style={styles.chips}>
        {(['seen', 'want'] as const).map((mode) => (
          <Chip
            key={mode}
            label={t(`wall.${mode}`)}
            selected={as === mode}
            onPress={() => setAs(mode)}
          />
        ))}
      </View>
      <View style={styles.grid}>
        {titles.slice(0, shown).map((title) => {
          const name = title.title ?? title.name ?? '';
          return (
            <View key={keyOf(title)} style={{ width: `${100 / (width >= 700 ? 6 : 3)}%` }}>
              <View style={styles.cell}>
                <PosterTile
                  title={title}
                  name={name}
                  mark={marks[keyOf(title)]}
                  onPress={() => void tap(title, name)}
                />
              </View>
            </View>
          );
        })}
      </View>
      {error ? (
        <AppText
          accessibilityLiveRegion="polite"
          variant="caption"
          style={{ color: theme.danger }}
        >
          {error}
        </AppText>
      ) : null}
      {count > 0 ? <AppButton label={t('wall.done')} onPress={onDone} /> : null}
      {shown < titles.length ? (
        <AppButton
          label={t('wall.more')}
          variant="secondary"
          onPress={() => setShown(shown + PAGE)}
        />
      ) : null}
    </View>
  );
}

/** Well-known posters to tap. Searching for thirty films one by one is what
 *  most new accounts never did. */
export function PosterWall({
  startOpen,
  onDone,
}: {
  startOpen: boolean;
  /** The posters go, and with them the place on the screen. */
  onDone: () => void;
}) {
  const theme = useTheme();
  const t = useT();
  const [open, setOpen] = useState(startOpen);
  const Chevron = open ? ChevronUp : ChevronDown;

  return (
    <View style={[styles.card, { borderColor: theme.border, backgroundColor: theme.elevated }]}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('wall.title')}
        accessibilityState={{ expanded: open }}
        onPress={() => setOpen(!open)}
        style={({ pressed }) => [styles.toggle, { opacity: pressed ? 0.7 : 1 }]}
      >
        <Sparkles color={theme.primary} size={24} />
        <View style={styles.toggleCopy}>
          <AppText variant="section">{t('wall.title')}</AppText>
          {open ? null : (
            <AppText variant="caption" muted>
              {t('wall.hint')}
            </AppText>
          )}
        </View>
        <Chevron color={theme.mutedText} size={20} />
      </Pressable>
      {open ? (
        <Posters
          onDone={() => {
            setOpen(false);
            onDone();
          }}
        />
      ) : null}
    </View>
  );
}

const styles = StyleSheet.create({
  card: { borderWidth: 1, borderRadius: radius.lg, padding: spacing.lg },
  toggle: { minHeight: 44, flexDirection: 'row', alignItems: 'center', gap: spacing.md },
  toggleCopy: { flex: 1 },
  panel: { gap: spacing.md, paddingTop: spacing.sm },
  chips: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
  grid: { flexDirection: 'row', flexWrap: 'wrap', marginHorizontal: -spacing.xs },
  cell: { padding: spacing.xs },
  frame: { borderWidth: 2, borderRadius: radius.md, overflow: 'hidden' },
  poster: { width: '100%', aspectRatio: 2 / 3 },
  markLayer: {
    position: 'absolute',
    top: 0,
    right: 0,
    bottom: 0,
    left: 0,
    alignItems: 'center',
    justifyContent: 'center',
  },
  mark: { borderRadius: 20, padding: spacing.sm },
});
