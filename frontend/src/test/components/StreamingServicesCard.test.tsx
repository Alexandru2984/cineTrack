import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import { StreamingServicesCard } from '@/components/StreamingServicesCard';

const mocks = vi.hoisted(() => ({ get: vi.fn(), put: vi.fn(), delete: vi.fn() }));

vi.mock('@/lib/api', () => ({
  default: { get: mocks.get, put: mocks.put, delete: mocks.delete },
  getApiErrorMessage: (_: unknown, fallback: string) => fallback,
}));

const service = (provider_id: number, name: string, well_known: boolean, selected = false) => ({
  provider_id,
  name,
  logo_path: null,
  well_known,
  selected,
});

function show() {
  render(
    <QueryClientProvider
      client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}
    >
      <MemoryRouter>
        <StreamingServicesCard />
      </MemoryRouter>
    </QueryClientProvider>,
  );
}

const button = (name: string) => screen.findByRole('button', { name });

beforeEach(() => {
  vi.clearAllMocks();
  mocks.get.mockResolvedValue({
    data: {
      region: 'RO',
      services: [
        service(8, 'Netflix', true),
        service(1899, 'HBO Max', true, true),
        service(190, 'Curiosity Stream', false),
        service(551, 'Magellan TV', false, true),
      ],
    },
  });
  mocks.put.mockResolvedValue({});
  mocks.delete.mockResolvedValue({});
});

describe('StreamingServicesCard', () => {
  it('shows the well known and the picked, and the rest on request', async () => {
    show();
    expect(await button('Netflix')).toHaveAttribute('aria-pressed', 'false');
    expect(await button('HBO Max')).toHaveAttribute('aria-pressed', 'true');
    expect(await button('Magellan TV')).toBeInTheDocument();
    expect(screen.queryByRole('button', { name: 'Curiosity Stream' })).not.toBeInTheDocument();
    expect(screen.getByText('Services in Romania.')).toBeInTheDocument();

    await userEvent.click(await button('Show all (4)'));
    expect(await button('Curiosity Stream')).toBeInTheDocument();
  });

  it('saves each tick by itself', async () => {
    show();
    await userEvent.click(await button('Netflix'));
    expect(mocks.put).toHaveBeenCalledWith('/media/streaming-services/8');
    expect(await button('Netflix')).toHaveAttribute('aria-pressed', 'true');
    expect(await screen.findByText(/Looking up the titles/)).toBeInTheDocument();

    await userEvent.click(await button('HBO Max'));
    expect(mocks.delete).toHaveBeenCalledWith('/media/streaming-services/1899');
    expect(await button('HBO Max')).toHaveAttribute('aria-pressed', 'false');
  });

  it('takes back only the tick that could not be saved', async () => {
    mocks.put.mockRejectedValueOnce(new Error('offline'));
    show();
    await userEvent.click(await button('Netflix'));

    expect(await screen.findByText('Could not save. Try again.')).toBeInTheDocument();
    await waitFor(async () =>
      expect(await button('Netflix')).toHaveAttribute('aria-pressed', 'false'),
    );
    expect(await button('HBO Max')).toHaveAttribute('aria-pressed', 'true');
  });

  it('says so when the list cannot be loaded', async () => {
    mocks.get.mockRejectedValueOnce(new Error('offline'));
    show();
    expect(await screen.findByRole('alert')).toHaveTextContent('Could not load the services.');
  });
});
