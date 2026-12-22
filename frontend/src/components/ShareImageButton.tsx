import { Download, Loader2, Share2 } from 'lucide-react';
import { useState } from 'react';

import { useT } from '@/hooks/useT';
import { saveFile } from '@/lib/download';

/** Whether this browser can hand a picture to another app. Desktop ones mostly
 *  cannot, and get a download instead. */
function canShareImages(): boolean {
  const probe = new File([], 'recap.png', { type: 'image/png' });
  return typeof navigator.share === 'function' && navigator.canShare?.({ files: [probe] }) === true;
}

/** Fetches a picture drawn by the server and hands it over. `fetchCard` should
 *  keep what it fetched for a moment: see `expired` below. */
export function ShareImageButton({
  fetchCard,
  name,
  className = '',
  buttonClassName = 'rounded-full bg-white px-6 text-violet-950 hover:bg-violet-100',
}: {
  fetchCard: () => Promise<Blob>;
  name: string;
  className?: string;
  buttonClassName?: string;
}) {
  const t = useT();
  const [state, setState] = useState<'idle' | 'busy' | 'ready' | 'error'>('idle');
  const native = canShareImages();

  const share = async () => {
    setState('busy');
    let card: Blob;
    try {
      card = await fetchCard();
    } catch {
      setState('error');
      return;
    }
    if (!native) {
      saveFile(card, name);
      setState('idle');
      return;
    }
    try {
      await navigator.share({ files: [new File([card], name, { type: 'image/png' })] });
      setState('idle');
    } catch (error) {
      // A browser lets a page open the share sheet only for a few seconds after
      // a tap. If drawing the picture took longer, it is ready now and the next
      // tap opens the sheet at once. Anything else is the sheet being closed.
      const expired = error instanceof DOMException && error.name === 'NotAllowedError';
      setState(expired ? 'ready' : 'idle');
    }
  };

  const Icon = state === 'busy' ? Loader2 : native ? Share2 : Download;
  return (
    <div className={className}>
      <button
        type="button"
        onClick={() => void share()}
        disabled={state === 'busy'}
        className={`inline-flex min-h-11 items-center justify-center gap-2 py-2 text-sm font-semibold disabled:opacity-70 ${buttonClassName}`}
      >
        <Icon className={`h-4 w-4 ${state === 'busy' ? 'animate-spin' : ''}`} aria-hidden="true" />
        {state === 'busy'
          ? t('recap.preparingImage')
          : native
            ? t('recap.shareImage')
            : t('recap.downloadImage')}
      </button>
      <p role="status" className="mt-2 text-sm empty:hidden">
        {state === 'ready' ? t('recap.imageReady') : state === 'error' ? t('recap.imageError') : null}
      </p>
    </div>
  );
}
