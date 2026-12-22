import { Check, Loader2, MonitorPlay } from 'lucide-react';
import { useState } from 'react';
import { Link } from 'react-router';

import { useStreamingServices, useToggleStreamingService } from '@/hooks/useStreamingServices';
import { useT } from '@/hooks/useT';
import { getApiErrorMessage } from '@/lib/api';
import { countryName, getLogoUrl } from '@/lib/utils';
import { useLocaleStore } from '@/store/locale';

/** Settings section to say which streaming services the member has. */
export function StreamingServicesCard() {
  const t = useT();
  const tag = useLocaleStore((state) => state.locale) === 'ro' ? 'ro-RO' : 'en-US';
  const { data, isError, error, refetch } = useStreamingServices();
  const toggle = useToggleStreamingService();
  const [showAll, setShowAll] = useState(false);

  const services = data?.services ?? [];
  // One picked from the long list stays in sight, or it could not be found to
  // be taken off.
  const short = services.filter((service) => service.well_known || service.selected);
  const visible = showAll || short.length === 0 ? services : short;
  const country = data ? countryName(data.region, tag) : '';

  return (
    <section
      id="services"
      tabIndex={-1}
      className="scroll-mt-20 rounded-lg border border-[hsl(var(--border))] p-4 focus:outline-none focus-visible:ring-2 focus-visible:ring-[hsl(var(--ring))] sm:p-6"
    >
      <h2 className="flex items-center gap-2 text-lg font-semibold">
        <MonitorPlay className="h-5 w-5 text-[hsl(var(--primary))]" aria-hidden="true" />
        {t('services.title')}
      </h2>
      <p className="mt-1 text-sm text-[hsl(var(--muted-foreground))]">
        {t('services.description')}
      </p>

      {isError ? (
        <div role="alert" className="mt-4 flex flex-wrap items-center gap-3 text-sm">
          <p>{getApiErrorMessage(error, t('services.loadError'))}</p>
          <button
            type="button"
            onClick={() => void refetch()}
            className="rounded-md border border-[hsl(var(--border))] px-3 py-2 font-medium hover:bg-[hsl(var(--accent))]"
          >
            {t('calendar.retry')}
          </button>
        </div>
      ) : !data ? (
        <div className="flex h-24 items-center justify-center" role="status">
          <Loader2 className="h-5 w-5 animate-spin" aria-hidden="true" />
          <span className="sr-only">{t('common.loading')}</span>
        </div>
      ) : (
        <>
          <p className="mt-3 text-sm">
            {t(services.length > 0 ? 'services.region' : 'services.none', { country })}{' '}
            <Link
              to="/calendar"
              className="font-medium text-[hsl(var(--primary))] hover:underline"
            >
              {t('services.changeRegion')}
            </Link>
          </p>
          <ul className="mt-4 grid grid-cols-2 gap-2 sm:grid-cols-3" aria-label={t('services.title')}>
            {visible.map((service) => (
              <li key={service.provider_id}>
                <button
                  type="button"
                  aria-pressed={service.selected}
                  onClick={() =>
                    toggle.mutate({
                      providerId: service.provider_id,
                      selected: !service.selected,
                    })
                  }
                  className="flex min-h-14 w-full items-center gap-2 rounded-lg border border-[hsl(var(--border))] p-2 text-left text-sm font-medium transition-colors hover:bg-[hsl(var(--secondary))] aria-pressed:border-[hsl(var(--primary))] aria-pressed:ring-1 aria-pressed:ring-[hsl(var(--primary))]"
                >
                  {/* The tick sits on the logo: beside the name it would take the
                      room "SkyShowtime" needs on a phone. */}
                  <span className="relative h-9 w-9 shrink-0">
                    {service.logo_path ? (
                      <img
                        src={getLogoUrl(service.logo_path)}
                        alt=""
                        loading="lazy"
                        className="h-full w-full rounded-md"
                      />
                    ) : (
                      <span className="block h-full w-full rounded-md bg-[hsl(var(--muted))]" />
                    )}
                    {service.selected && (
                      <span className="absolute -bottom-1 -right-1 rounded-full bg-[hsl(var(--primary))] p-0.5 text-[hsl(var(--primary-foreground))] ring-2 ring-[hsl(var(--background))]">
                        <Check className="h-3 w-3" strokeWidth={3} aria-hidden="true" />
                      </span>
                    )}
                  </span>
                  <span className="min-w-0 flex-1 break-words leading-tight">{service.name}</span>
                </button>
              </li>
            ))}
          </ul>
          {short.length > 0 && short.length < services.length && (
            <button
              type="button"
              aria-expanded={showAll}
              onClick={() => setShowAll(!showAll)}
              className="mt-3 min-h-9 text-sm font-medium text-[hsl(var(--primary))] hover:underline"
            >
              {showAll ? t('services.showLess') : t('services.showAll', { count: services.length })}
            </button>
          )}
          <div aria-live="polite" className="mt-2 text-sm empty:hidden">
            {toggle.isError ? (
              <p className="text-[hsl(var(--destructive))]">
                {getApiErrorMessage(toggle.error, t('services.saveError'))}
              </p>
            ) : toggle.isSuccess && toggle.variables.selected ? (
              <p className="text-[hsl(var(--muted-foreground))]">{t('services.checking')}</p>
            ) : null}
          </div>
          {/* JustWatch attribution is required wherever this data is shown. */}
          <p className="mt-3 text-xs text-[hsl(var(--muted-foreground))]">
            {t('watchProviders.attributionPre')}{' '}
            <a
              href="https://www.justwatch.com"
              target="_blank"
              rel="noopener noreferrer"
              className="font-medium text-[hsl(var(--primary))] hover:underline"
            >
              JustWatch
            </a>
            .
          </p>
        </>
      )}
    </section>
  );
}
