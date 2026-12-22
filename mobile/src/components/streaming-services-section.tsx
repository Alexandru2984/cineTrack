import { Image } from 'expo-image';
import { Check, MonitorPlay } from 'lucide-react-native';
import { useState } from 'react';
import { Linking, Pressable, StyleSheet, View } from 'react-native';

import { AppButton } from '@/components/app-button';
import { AppText } from '@/components/app-text';
import { imageUrl } from '@/components/poster';
import { ErrorState, LoadingState } from '@/components/screen-state';
import { radius, spacing } from '@/constants/theme';
import { useStreamingServices, useToggleStreamingService } from '@/hooks/use-streaming-services';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { getErrorMessage } from '@/lib/http';

/** Settings section to say which streaming services the member has. The country
 *  they are listed for is the section above. */
export function StreamingServicesSection() {
  const theme = useTheme();
  const t = useT();
  const { data, isError, error, refetch } = useStreamingServices();
  const toggle = useToggleStreamingService();
  const [showAll, setShowAll] = useState(false);

  const services = data?.services ?? [];
  // One picked from the long list stays in sight, or it could not be found to
  // be taken off.
  const short = services.filter((service) => service.well_known || service.selected);
  const visible = showAll || short.length === 0 ? services : short;

  return (
    <View style={[styles.section, { borderBottomColor: theme.border }]}>
      <View style={styles.heading}>
        <MonitorPlay color={theme.primary} size={20} />
        <View style={styles.headingCopy}>
          <AppText variant="section">{t('services.title')}</AppText>
          <AppText variant="caption" muted>
            {t('services.description')}
          </AppText>
        </View>
      </View>

      {isError ? (
        <ErrorState
          message={getErrorMessage(error, t('services.loadError'))}
          onRetry={() => void refetch()}
        />
      ) : !data ? (
        <LoadingState />
      ) : (
        <>
          {services.length === 0 ? (
            <AppText muted>{t('services.none', { country: data.region })}</AppText>
          ) : null}
          <View style={styles.services}>
            {visible.map((service) => {
              const logo = imageUrl(service.logo_path, 'w92');
              return (
                <Pressable
                  key={service.provider_id}
                  accessibilityRole="checkbox"
                  accessibilityLabel={service.name}
                  accessibilityState={{ checked: service.selected }}
                  onPress={() =>
                    toggle.mutate({
                      providerId: service.provider_id,
                      selected: !service.selected,
                    })
                  }
                  style={({ pressed }) => [
                    styles.service,
                    {
                      borderColor: service.selected ? theme.primary : theme.border,
                      backgroundColor: service.selected ? theme.primarySoft : theme.elevated,
                      opacity: pressed ? 0.75 : 1,
                    },
                  ]}
                >
                  {/* The tick sits on the logo: beside the name it would take
                      the room "SkyShowtime" needs. */}
                  <View>
                    {logo ? (
                      <Image accessible={false} source={{ uri: logo }} style={styles.logo} />
                    ) : (
                      <View style={[styles.logo, { backgroundColor: theme.surface }]} />
                    )}
                    {service.selected ? (
                      <View style={[styles.tick, { backgroundColor: theme.primary }]}>
                        <Check color="#FFFFFF" size={12} strokeWidth={3} />
                      </View>
                    ) : null}
                  </View>
                  <AppText variant="label" numberOfLines={2} style={styles.name}>
                    {service.name}
                  </AppText>
                </Pressable>
              );
            })}
          </View>
          {short.length > 0 && short.length < services.length ? (
            <AppButton
              label={
                showAll ? t('services.showLess') : t('services.showAll', { count: services.length })
              }
              variant="secondary"
              compact
              onPress={() => setShowAll(!showAll)}
            />
          ) : null}
          {toggle.isError ? (
            <AppText
              accessibilityLiveRegion="polite"
              variant="caption"
              style={{ color: theme.danger }}
            >
              {getErrorMessage(toggle.error, t('services.saveError'))}
            </AppText>
          ) : toggle.isSuccess && toggle.variables.selected ? (
            <AppText accessibilityLiveRegion="polite" variant="caption" muted>
              {t('services.checking')}
            </AppText>
          ) : null}
          {/* JustWatch attribution is required wherever this data is shown. */}
          <Pressable
            accessibilityRole="link"
            onPress={() => void Linking.openURL('https://www.justwatch.com').catch(() => undefined)}
          >
            <AppText variant="caption" muted>
              {t('watchProviders.attributionPre')}{' '}
              <AppText variant="caption" style={{ color: theme.primary }}>
                JustWatch
              </AppText>
              .
            </AppText>
          </Pressable>
        </>
      )}
    </View>
  );
}

const styles = StyleSheet.create({
  section: {
    gap: spacing.md,
    paddingVertical: spacing.lg,
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  heading: { flexDirection: 'row', alignItems: 'center', gap: spacing.md },
  headingCopy: { flex: 1, gap: 2 },
  services: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
  service: {
    minHeight: 56,
    flexBasis: '47%',
    flexGrow: 1,
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.sm,
    borderWidth: 1,
    borderRadius: radius.lg,
    padding: spacing.sm,
  },
  logo: { width: 36, height: 36, borderRadius: radius.md },
  tick: { position: 'absolute', right: -4, bottom: -4, borderRadius: 8, padding: 2 },
  name: { flex: 1 },
});
