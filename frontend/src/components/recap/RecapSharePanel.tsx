import { Check, Copy, Share2 } from 'lucide-react';
import { useState } from 'react';

import { RecapImageButton } from '@/components/recap/RecapImageButton';
import { Switch } from '@/components/Switch';
import { useRecapShare, useSetRecapShare } from '@/hooks/useRecap';
import { useT } from '@/hooks/useT';

/** Everything the member can do with their finished recap: send the picture, or
 *  switch on a public link and send that. */
export function RecapSharePanel({ year }: { year: number }) {
  const t = useT();
  const share = useRecapShare(year);
  const setShare = useSetRecapShare(year);
  const [copied, setCopied] = useState(false);
  const link = share.data;
  const address = link ? `${window.location.origin}/recap/${link.id}` : '';
  const native = typeof navigator.share === 'function';

  const send = async () => {
    try {
      if (native) {
        await navigator.share({ url: address });
      } else {
        await navigator.clipboard.writeText(address);
        setCopied(true);
        window.setTimeout(() => setCopied(false), 2000);
      }
    } catch {
      // The sheet was closed, or the clipboard is blocked and the address is
      // selectable in the field.
    }
  };

  const SendIcon = native ? Share2 : copied ? Check : Copy;
  return (
    <section
      aria-labelledby="recap-share-heading"
      className="rounded-xl border border-[hsl(var(--border))] p-5"
    >
      <h2 id="recap-share-heading" className="text-lg font-semibold">
        {t('recap.shareTitle')}
      </h2>
      <p className="mt-1 text-sm text-[hsl(var(--muted-foreground))]">{t('recap.shareImageHint')}</p>
      <RecapImageButton year={year} className="mt-4 [&>button]:border [&>button]:border-[hsl(var(--border))]" />

      <div className="mt-5 border-t border-[hsl(var(--border))] pt-5">
        <div className="flex items-start justify-between gap-4">
          <div>
            <h3 className="font-medium">{t('recap.linkTitle')}</h3>
            <p className="mt-1 text-sm text-[hsl(var(--muted-foreground))]">{t('recap.linkHint')}</p>
          </div>
          <Switch
            label={t('recap.linkTitle')}
            checked={Boolean(link)}
            disabled={share.isPending || share.isError || setShare.isPending}
            onCheckedChange={(on) => setShare.mutate(on ? { show_username: false } : null)}
          />
        </div>
        {link && (
          <div className="mt-4 space-y-4">
            <div className="flex items-center justify-between gap-4">
              <span className="text-sm">{t('recap.linkName')}</span>
              <Switch
                label={t('recap.linkName')}
                checked={link.show_username}
                disabled={setShare.isPending}
                onCheckedChange={(on) => setShare.mutate({ show_username: on })}
              />
            </div>
            <div className="flex flex-col gap-2 sm:flex-row">
              <input
                type="text"
                readOnly
                value={address}
                aria-label={t('recap.linkAddress')}
                onFocus={(event) => event.currentTarget.select()}
                className="min-w-0 flex-1 rounded-md border border-[hsl(var(--input))] bg-transparent px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-[hsl(var(--ring))]"
              />
              <button
                type="button"
                onClick={() => void send()}
                className="inline-flex min-h-10 items-center justify-center gap-2 rounded-md bg-[hsl(var(--primary))] px-4 py-2 text-sm font-medium text-[hsl(var(--primary-foreground))] hover:opacity-90"
              >
                <SendIcon className="h-4 w-4" aria-hidden="true" />
                {native ? t('recap.shareLink') : copied ? t('common.copied') : t('common.copy')}
              </button>
            </div>
          </div>
        )}
        {(setShare.isError || share.isError) && (
          <p role="alert" className="mt-3 text-sm text-[hsl(var(--destructive))]">
            {t('recap.linkError')}
          </p>
        )}
      </div>
    </section>
  );
}
