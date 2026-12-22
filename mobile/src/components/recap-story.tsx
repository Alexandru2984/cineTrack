import { ChevronLeft, ChevronRight, X } from 'lucide-react-native';
import { useState, type ReactNode } from 'react';
import { Modal, Pressable, ScrollView, StyleSheet, useWindowDimensions, View } from 'react-native';
import { SafeAreaView } from 'react-native-safe-area-context';
import Svg, { Defs, LinearGradient, Rect, Stop } from 'react-native-svg';

import { AppText } from '@/components/app-text';
import { Poster } from '@/components/poster';
import { spacing } from '@/constants/theme';
import { useT } from '@/hooks/use-t';
import { getFormatLocaleTag } from '@/lib/format';
import { languageName, partOfDay, weekdayName } from '@/lib/recap';
import type { WrappedStats } from '@/types';

const TINTS = ['#6D28D9', '#A21CAF', '#4338CA', '#BE123C'];

const Lead = ({ children }: { children: ReactNode }) => (
  <AppText style={styles.lead}>{children}</AppText>
);
const Big = ({ children }: { children: ReactNode }) => (
  <AppText style={styles.big} adjustsFontSizeToFit numberOfLines={1}>
    {children}
  </AppText>
);
const Headline = ({ children }: { children: ReactNode }) => (
  <AppText style={styles.headline} numberOfLines={4}>
    {children}
  </AppText>
);
const Detail = ({ children }: { children: ReactNode }) => (
  <AppText style={styles.detail}>{children}</AppText>
);

/** One slide per thing worth saying about the year; what a year has nothing to
 *  say about gets none. The same slides as the web's `RecapStory`. */
function useSlides(recap: WrappedStats, finale: ReactNode): { key: string; content: ReactNode }[] {
  const t = useT();
  const tag = getFormatLocaleTag();
  const number = (value: number, digits = 0) =>
    new Intl.NumberFormat(tag, { maximumFractionDigits: digits }).format(value);
  const top = recap.top_shows[0];
  const [genre, ...otherGenres] = recap.top_genres;
  const languages = recap.languages.map((entry) => languageName(entry.code)).filter(Boolean);

  const slides: { key: string; content: ReactNode }[] = [
    {
      key: 'intro',
      content: (
        <>
          <Lead>{t('recap.yearMine')}</Lead>
          <Big>{recap.year}</Big>
        </>
      ),
    },
    {
      key: 'hours',
      content: (
        <>
          <Lead>{t('recap.hoursLead')}</Lead>
          <Big>{number(Math.round(recap.total_hours))}</Big>
          <Headline>{t('recap.hoursUnit')}</Headline>
          {recap.total_hours >= 48 ? (
            <Detail>{t('recap.hoursInDays', { days: number(recap.total_hours / 24, 1) })}</Detail>
          ) : null}
          <Detail>
            {t('recap.moviesAndEpisodes', {
              movies: number(recap.movies_watched),
              episodes: number(recap.episodes_watched),
            })}
          </Detail>
        </>
      ),
    },
  ];
  if (top) {
    slides.push({
      key: 'top',
      content: (
        <>
          <Lead>{t('recap.topLead')}</Lead>
          <Poster path={top.poster_path} width={190} height={285} />
          <Headline>{top.title}</Headline>
          <Detail>
            {t(top.count === 1 ? 'wrapped.playsOne' : 'wrapped.playsMany', {
              count: number(top.count),
            })}
          </Detail>
        </>
      ),
    });
  }
  if (recap.top_shows.length >= 3) {
    slides.push({
      key: 'top-five',
      content: (
        <>
          <Lead>{t('recap.topFiveLead', { count: recap.top_shows.length })}</Lead>
          <View style={styles.ranking}>
            {recap.top_shows.map((title, index) => (
              <View key={`${title.media_type}:${title.tmdb_id}`} style={styles.ranked}>
                <AppText style={styles.rank}>{index + 1}</AppText>
                <Poster path={title.poster_path} width={52} height={78} />
                <AppText style={styles.rankedTitle} numberOfLines={2}>
                  {title.title}
                </AppText>
              </View>
            ))}
          </View>
        </>
      ),
    });
  }
  if (genre) {
    slides.push({
      key: 'genre',
      content: (
        <>
          <Lead>{t('recap.genreLead')}</Lead>
          <Headline>{genre.genre}</Headline>
          {otherGenres.length > 0 ? (
            <Detail>
              {t('recap.genreRest', {
                genres: otherGenres.slice(0, 3).map((entry) => entry.genre).join(', '),
              })}
            </Detail>
          ) : null}
        </>
      ),
    });
  }
  if (recap.busiest_day) {
    const day = new Intl.DateTimeFormat(tag, { day: 'numeric', month: 'long' }).format(
      new Date(`${recap.busiest_day.date}T12:00:00`),
    );
    slides.push({
      key: 'busiest',
      content: (
        <>
          <Lead>{t('recap.busiestLead')}</Lead>
          <Headline>{day}</Headline>
          <Detail>{t('recap.busiestDetail', { count: number(recap.busiest_day.count) })}</Detail>
          <Detail>{t('recap.hoursValue', { hours: number(recap.busiest_day.hours, 1) })}</Detail>
        </>
      ),
    });
  }
  if (recap.peak_weekday !== null && recap.peak_hour !== null) {
    slides.push({
      key: 'habit',
      content: (
        <>
          <Lead>{t('recap.habitLead')}</Lead>
          <Headline>{t(`recap.${partOfDay(recap.peak_hour)}`)}</Headline>
          <Detail>
            {t('recap.habitDetail', {
              weekday: weekdayName(recap.peak_weekday),
              hour: `${String(recap.peak_hour).padStart(2, '0')}:00`,
            })}
          </Detail>
        </>
      ),
    });
  }
  if (recap.language_count >= 2) {
    slides.push({
      key: 'languages',
      content: (
        <>
          <Lead>{t('recap.languagesLead')}</Lead>
          <Big>{number(recap.language_count)}</Big>
          <Headline>{t('recap.languagesUnit')}</Headline>
          {languages.length > 0 ? <Detail>{languages.join(', ')}</Detail> : null}
        </>
      ),
    });
  }
  if (recap.longest_streak >= 2) {
    slides.push({
      key: 'streak',
      content: (
        <>
          <Lead>{t('recap.streakLead')}</Lead>
          <Big>{number(recap.longest_streak)}</Big>
          <Headline>{t('recap.streakUnit')}</Headline>
          {recap.shows_completed > 0 ? (
            <Detail>{t('recap.showsCompleted', { count: number(recap.shows_completed) })}</Detail>
          ) : null}
        </>
      ),
    });
  }
  slides.push({
    key: 'finale',
    content: (
      <>
        <Lead>{t('recap.finaleLead', { year: recap.year })}</Lead>
        <View style={styles.finalePosters}>
          {recap.top_shows.slice(0, 3).map((title) => (
            <Poster
              key={`${title.media_type}:${title.tmdb_id}`}
              path={title.poster_path}
              width={92}
              height={138}
            />
          ))}
        </View>
        <View style={styles.totals}>
          {(
            [
              ['recap.hoursUnit', Math.round(recap.total_hours)],
              ['recap.titles', recap.distinct_titles],
              ['recap.episodes', recap.episodes_watched],
            ] as const
          ).map(([label, value]) => (
            <View key={label} accessible style={styles.total}>
              <AppText style={styles.totalValue}>{number(value)}</AppText>
              <AppText style={styles.totalLabel}>{t(label)}</AppText>
            </View>
          ))}
        </View>
        {finale}
      </>
    ),
  });
  return slides;
}

/** The recap told one thing at a time, over the whole screen. It moves only
 *  when tapped, so nobody is left behind by a timer. */
export function RecapStory({
  recap,
  finale,
  onClose,
}: {
  recap: WrappedStats;
  finale: ReactNode;
  onClose: () => void;
}) {
  const t = useT();
  const { width } = useWindowDimensions();
  const slides = useSlides(recap, finale);
  const [index, setIndex] = useState(0);
  const last = slides.length - 1;
  const move = (step: number) =>
    setIndex((value) => Math.max(0, Math.min(last, value + step)));

  return (
    <Modal visible animationType="fade" statusBarTranslucent onRequestClose={onClose}>
      <View style={styles.screen}>
        <Svg style={StyleSheet.absoluteFill} width="100%" height="100%">
          <Defs>
            <LinearGradient id="recap" x1="0" y1="0" x2="0.6" y2="1">
              <Stop offset="0" stopColor={TINTS[index % TINTS.length]} />
              <Stop offset="0.55" stopColor="#2A0F52" />
              <Stop offset="1" stopColor="#0B0616" />
            </LinearGradient>
          </Defs>
          <Rect width="100%" height="100%" fill="url(#recap)" />
        </Svg>
        <SafeAreaView style={styles.safeArea}>
          <View style={styles.bars} accessible={false}>
            {slides.map((slide, position) => (
              <View
                key={slide.key}
                style={[styles.bar, { opacity: position <= index ? 1 : 0.3 }]}
              />
            ))}
          </View>
          <Pressable
            accessibilityRole="button"
            accessibilityLabel={t('recap.close')}
            onPress={onClose}
            style={[styles.round, styles.close]}
          >
            <X color="#FFFFFF" size={24} />
          </Pressable>

          <ScrollView contentContainerStyle={styles.scroll}>
            {/* The left third goes back and the rest goes on, as in every other
                story. The buttons below say the same to a screen reader, so
                this one stays out of its way. */}
            <Pressable
              accessible={false}
              onPress={(event) => move(event.nativeEvent.pageX < width / 3 ? -1 : 1)}
              style={styles.slide}
            >
              {slides[index].content}
            </Pressable>
          </ScrollView>

          <View style={styles.controls}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={t('recap.previous')}
              disabled={index === 0}
              onPress={() => move(-1)}
              style={[styles.round, styles.control, { opacity: index === 0 ? 0 : 1 }]}
            >
              <ChevronLeft color="#FFFFFF" size={24} />
            </Pressable>
            <AppText variant="caption" accessibilityLiveRegion="polite" style={styles.progress}>
              {t('recap.progress', { current: index + 1, total: slides.length })}
            </AppText>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={t('recap.next')}
              disabled={index === last}
              onPress={() => move(1)}
              style={[styles.round, styles.control, { opacity: index === last ? 0 : 1 }]}
            >
              <ChevronRight color="#FFFFFF" size={24} />
            </Pressable>
          </View>
        </SafeAreaView>
      </View>
    </Modal>
  );
}

const styles = StyleSheet.create({
  screen: { flex: 1, backgroundColor: '#0B0616' },
  safeArea: { flex: 1, paddingHorizontal: spacing.lg, paddingVertical: spacing.sm },
  bars: { flexDirection: 'row', gap: spacing.xs },
  bar: { flex: 1, height: 4, borderRadius: 2, backgroundColor: '#FFFFFF' },
  round: { width: 48, height: 48, borderRadius: 24, alignItems: 'center', justifyContent: 'center' },
  close: { alignSelf: 'flex-end' },
  control: { backgroundColor: 'rgba(255,255,255,0.15)' },
  controls: { flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' },
  progress: { color: 'rgba(255,255,255,0.7)' },
  scroll: { flexGrow: 1 },
  slide: {
    flexGrow: 1,
    width: '100%',
    maxWidth: 480,
    alignSelf: 'center',
    alignItems: 'center',
    justifyContent: 'center',
    gap: spacing.lg,
  },
  lead: { color: '#DDD6FE', fontSize: 18, lineHeight: 24, fontWeight: '600', textAlign: 'center' },
  big: { color: '#FFFFFF', fontSize: 84, lineHeight: 94, fontWeight: '800', textAlign: 'center' },
  headline: { color: '#FFFFFF', fontSize: 36, lineHeight: 42, fontWeight: '800', textAlign: 'center' },
  detail: { color: 'rgba(255,255,255,0.8)', fontSize: 17, lineHeight: 24, textAlign: 'center' },
  ranking: { width: '100%', gap: spacing.md },
  ranked: { flexDirection: 'row', alignItems: 'center', gap: spacing.lg },
  rank: { width: 28, color: '#C4B5FD', fontSize: 28, lineHeight: 34, fontWeight: '800', textAlign: 'right' },
  rankedTitle: { flex: 1, color: '#FFFFFF', fontSize: 17, lineHeight: 23, fontWeight: '600' },
  finalePosters: { flexDirection: 'row', gap: spacing.md },
  totals: { width: '100%', flexDirection: 'row', justifyContent: 'space-around' },
  total: { alignItems: 'center' },
  totalValue: { color: '#FFFFFF', fontSize: 30, lineHeight: 36, fontWeight: '800' },
  totalLabel: { color: '#DDD6FE', fontSize: 13, lineHeight: 18 },
});
