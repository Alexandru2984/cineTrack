import { ShareImageButton } from '@/components/ShareImageButton';
import { useRecapCard } from '@/hooks/useRecap';

export function RecapImageButton({ year, className }: { year: number; className?: string }) {
  return (
    <ShareImageButton
      fetchCard={useRecapCard(year)}
      name={`vazute-${year}.png`}
      className={className}
    />
  );
}
