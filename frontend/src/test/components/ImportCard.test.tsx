import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { ImportCard } from '@/components/ImportCard';
import type { ImportJob } from '@/types';

const mocks = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }));

vi.mock('@/lib/api', () => ({
  default: { get: mocks.get, post: mocks.post },
  getApiErrorMessage: (_: unknown, fallback: string) => fallback,
}));

const job = (over: Partial<ImportJob>): ImportJob => ({
  id: 'job-1',
  source: 'letterboxd',
  status: 'completed',
  totals: {
    shows: 0,
    movies: 12,
    episodes_linked: 0,
    episodes_date_only: 0,
    rewatches: 0,
    unresolved: ['Nobody Knows It'],
    watchlist: 3,
    ratings: 9,
    skipped: 0,
  },
  error: null,
  created_at: '2026-12-22T10:00:00Z',
  updated_at: '2026-12-22T10:01:00Z',
  ...over,
});

let jobs: ImportJob[];
let polled: ImportJob;

function show() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const invalidated = vi.spyOn(client, 'invalidateQueries');
  render(
    <QueryClientProvider client={client}>
      <ImportCard />
    </QueryClientProvider>,
  );
  return invalidated;
}

beforeEach(() => {
  vi.clearAllMocks();
  jobs = [];
  mocks.get.mockImplementation((path: string) =>
    Promise.resolve({ data: path === '/import/jobs' ? jobs : polled }),
  );
  mocks.post.mockResolvedValue({ data: { job_id: 'job-1' } });
});

describe('ImportCard', () => {
  it('sends the files of the chosen service and says what came in', async () => {
    polled = job({});
    const invalidated = show();
    await userEvent.click(await screen.findByRole('button', { name: 'Letterboxd' }));
    expect(screen.getByRole('link', { name: /Letterboxd/ })).toHaveAttribute(
      'href',
      'https://letterboxd.com/settings/data/',
    );
    const start = screen.getByRole('button', { name: 'Start import' });
    expect(start).toBeDisabled();
    const file = new File(['zip'], 'letterboxd.zip', { type: 'application/zip' });
    await userEvent.upload(screen.getByLabelText(/Choose the ZIP file/), file);
    await userEvent.click(start);

    expect(await screen.findByText('Letterboxd import complete')).toBeInTheDocument();
    const [path, form] = mocks.post.mock.calls[0];
    expect(path).toBe('/import/file');
    expect((form as FormData).getAll('file')).toEqual([file]);
    expect(screen.getByText('12 movies')).toBeInTheDocument();
    expect(screen.getByText('3 to watch')).toBeInTheDocument();
    expect(screen.getByText(/Nobody Knows It/)).toBeInTheDocument();
    // Every page shows the library in some way.
    await waitFor(() => expect(invalidated).toHaveBeenCalledWith());
    // And another one can follow.
    expect(screen.getByRole('button', { name: 'IMDb' })).toBeInTheDocument();
  });

  it('asks for nothing while an import is running', async () => {
    polled = job({ status: 'running' });
    jobs = [polled];
    show();
    expect(await screen.findByText(/Importing/)).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Letterboxd' })).not.toBeInTheDocument();
  });

  it('offers TV Time once', async () => {
    jobs = [job({}), job({ id: 'job-0', source: 'tvtime' })];
    show();
    await screen.findByText('Letterboxd import complete');
    await userEvent.click(screen.getByRole('button', { name: 'TV Time' }));
    expect(screen.getByText(/only be imported once/)).toBeInTheDocument();
    expect(screen.queryByLabelText(/shows.json/)).not.toBeInTheDocument();
  });

  it('shows the TV Time form to those who have not used it', async () => {
    jobs = [job({ status: 'failed', source: 'tvtime', totals: null, error: 'Broken' })];
    show();
    expect(await screen.findByText(/TV Time import failed: Broken/)).toBeInTheDocument();
    await userEvent.click(screen.getByRole('button', { name: 'TV Time' }));
    expect(screen.getByLabelText(/shows.json/)).toBeInTheDocument();
  });
});
