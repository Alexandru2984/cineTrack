import { fireEvent, render, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { RecapBanner } from '@/components/recap/RecapBanner';

const show = () =>
  render(
    <MemoryRouter>
      <RecapBanner />
    </MemoryRouter>,
  );

describe('RecapBanner', () => {
  beforeEach(() => {
    localStorage.clear();
    vi.useFakeTimers({ toFake: ['Date'] });
  });
  afterEach(() => vi.useRealTimers());

  it('announces the year that is ending, into January', () => {
    vi.setSystemTime(new Date(2027, 0, 3));
    show();
    expect(screen.getByText('Your 2026 recap is ready')).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'See it' })).toHaveAttribute('href', '/wrapped');
  });

  it('is gone out of season', () => {
    vi.setSystemTime(new Date(2027, 5, 3));
    show();
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
  });

  it('stays dismissed that year and returns the next', () => {
    vi.setSystemTime(new Date(2026, 11, 22));
    const first = show();
    fireEvent.click(screen.getByRole('button', { name: 'Hide this' }));
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
    first.unmount();

    const second = show();
    expect(screen.queryByRole('link')).not.toBeInTheDocument();
    second.unmount();

    vi.setSystemTime(new Date(2027, 11, 22));
    show();
    expect(screen.getByRole('link')).toBeInTheDocument();
  });
});
