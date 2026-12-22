import { router } from 'expo-router';
import { ChevronDown, ChevronUp, Wind } from 'lucide-react-native';
import { useEffect, useState } from 'react';
import { Pressable, StyleSheet, View } from 'react-native';

import { AppButton } from '@/components/app-button';
import { AppText } from '@/components/app-text';
import { Poster } from '@/components/poster';
import { LoadingState } from '@/components/screen-state';
import { radius, spacing } from '@/constants/theme';
import { useManySaves } from '@/hooks/use-many-saves';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import {
  answerQuiet,
  takeBackQuiet,
  useQuietTitles,
  type QuietAnswer,
} from '@/hooks/use-tracking';
import { episodeCode } from '@/lib/format';
import { getErrorMessage } from '@/lib/http';
import { elapsedLabel } from '@/lib/up-next';
import type { QuietItem, QuietResponse } from '@/types';

const ANSWERS = ['keep', 'on_hold', 'dropped'] as const;

interface QuestionsProps {
  quiet: QuietResponse;
  /** Asks for the next few. */
  onRunOut: () => void;
  loading: boolean;
}

/** One at a time. A list of ninety with a menu on each row is what is already
 *  below, and nobody goes through it. */
function Questions({ quiet, onRunOut, loading }: QuestionsProps) {
  const theme = useTheme();
  const t = useT();
  const { saving, refresh } = useManySaves();
  const [total] = useState(quiet.total);
  const [answered, setAnswered] = useState<{ item: QuietItem; answer: QuietAnswer }[]>([]);
  // Taken back, or refused by the server: asked again before the rest.
  const [again, setAgain] = useState<QuietItem[]>([]);
  const [error, setError] = useState<string>();

  const known = new Set(answered.map(({ item }) => item.id));
  const item = [...again, ...quiet.items].find((candidate) => !known.has(candidate.id));
  const last = answered.at(-1);
  const more = quiet.total > quiet.items.length;
  const finished = !item && !more;

  useEffect(() => {
    if (!item && more && !loading) onRunOut();
  }, [item, more, loading, onRunOut]);
  useEffect(() => {
    if (finished) refresh();
  }, [finished, refresh]);

  const askAgain = (back: QuietItem) => {
    setAnswered((list) => list.filter((entry) => entry.item.id !== back.id));
    setAgain((list) => [back, ...list.filter((other) => other.id !== back.id)]);
  };
  const reply = (current: QuietItem, answer: QuietAnswer) => {
    setError(undefined);
    setAnswered((list) => [...list, { item: current, answer }]);
    saving(answerQuiet(current.id, answer)).catch((failure) => {
      askAgain(current);
      setError(getErrorMessage(failure, t('quiet.saveError')));
    });
  };
  const undo = ({ item: current, answer }: { item: QuietItem; answer: QuietAnswer }) => {
    setError(undefined);
    askAgain(current);
    saving(takeBackQuiet(current.id, answer)).catch((failure) =>
      setError(getErrorMessage(failure, t('quiet.saveError'))),
    );
  };

  return (
    <View style={styles.panel}>
      {item ? (
        <>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={t('mediaCard.open', { title: item.title })}
            onPress={() =>
              router.push({
                pathname: '/media/[id]',
                params: { id: String(item.tmdb_id), type: item.media_type },
              })
            }
            style={({ pressed }) => [styles.title, { opacity: pressed ? 0.75 : 1 }]}
          >
            <Poster path={item.poster_path} width={84} height={126} />
            <View style={styles.titleCopy}>
              <AppText variant="caption" muted>
                {t('quiet.progress', { current: Math.min(answered.length + 1, total), total })}
              </AppText>
              <AppText variant="section" numberOfLines={2}>
                {item.title}
              </AppText>
              <AppText variant="caption" muted>
                {item.last_watched_at
                  ? t('quiet.lastWatched', { when: elapsedLabel(t, item.last_watched_at) })
                  : t('quiet.neverStarted', { when: elapsedLabel(t, item.added_at) })}
              </AppText>
              {item.last_watched_at &&
              item.season_number !== null &&
              item.episode_number !== null ? (
                <AppText variant="caption" muted>
                  {t('quiet.next', {
                    episode: episodeCode(item.season_number, item.episode_number),
                  })}
                </AppText>
              ) : null}
            </View>
          </Pressable>
          <View style={styles.answers}>
            {ANSWERS.map((answer) => (
              <AppButton
                key={answer}
                label={t(`quiet.${answer}`)}
                variant="secondary"
                compact
                onPress={() => reply(item, answer)}
              />
            ))}
          </View>
        </>
      ) : finished ? (
        <AppText accessibilityLiveRegion="polite">{t('quiet.finished')}</AppText>
      ) : (
        <LoadingState />
      )}

      {error ? (
        <AppText accessibilityLiveRegion="polite" variant="caption" style={{ color: theme.danger }}>
          {error}
        </AppText>
      ) : last ? (
        <View accessibilityLiveRegion="polite" style={styles.undo}>
          <AppText variant="caption" muted style={styles.undoCopy}>
            {t(`quiet.said_${last.answer}`, { title: last.item.title })}
          </AppText>
          <AppButton
            label={t('quiet.undo')}
            variant="secondary"
            compact
            onPress={() => undo(last)}
          />
        </View>
      ) : null}
    </View>
  );
}

/** What is marked as being watched and has not been touched for two months. */
export function QuietTitles() {
  const theme = useTheme();
  const t = useT();
  const [open, setOpen] = useState(false);
  const quiet = useQuietTitles();
  const { data, refetch } = quiet;
  const Chevron = open ? ChevronUp : ChevronDown;

  if (!data || (data.total === 0 && !open)) return null;
  return (
    <View style={[styles.card, { borderColor: theme.border, backgroundColor: theme.elevated }]}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('quiet.title')}
        accessibilityState={{ expanded: open }}
        onPress={() => setOpen(!open)}
        style={({ pressed }) => [styles.toggle, { opacity: pressed ? 0.7 : 1 }]}
      >
        <Wind color={theme.primary} size={24} />
        <View style={styles.toggleCopy}>
          <AppText variant="section">{t('quiet.title')}</AppText>
          {open ? null : (
            <AppText variant="caption" muted>
              {data.total === 1 ? t('quiet.hintOne') : t('quiet.hint', { count: data.total })}
            </AppText>
          )}
        </View>
        <Chevron color={theme.mutedText} size={20} />
      </Pressable>
      {open ? <Questions quiet={data} onRunOut={refetch} loading={quiet.isFetching} /> : null}
    </View>
  );
}

const styles = StyleSheet.create({
  card: { borderWidth: 1, borderRadius: radius.lg, padding: spacing.lg },
  toggle: { minHeight: 44, flexDirection: 'row', alignItems: 'center', gap: spacing.md },
  toggleCopy: { flex: 1 },
  panel: { gap: spacing.md, paddingTop: spacing.md },
  title: { flexDirection: 'row', gap: spacing.md },
  titleCopy: { flex: 1, gap: spacing.xs },
  answers: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
  undo: { flexDirection: 'row', alignItems: 'center', gap: spacing.md },
  undoCopy: { flex: 1 },
});
