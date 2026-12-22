import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { RecapSharePanel } from '@/components/recap/RecapSharePanel';
import { ShareImageButton } from '@/components/recap/ShareImageButton';

const mocks = vi.hoisted(() => ({
  get: vi.fn(),
  put: vi.fn(),
  delete: vi.fn(),
  saveFile: vi.fn(),
}));

vi.mock('@/lib/api', () => ({ default: mocks }));
vi.mock('@/lib/download', () => ({ saveFile: mocks.saveFile }));

const CARD = new Blob(['png'], { type: 'image/png' });
const LINK = { id: '5c1f3a52-0000-4000-8000-000000000001', year: 2026, show_username: false };

function show(element: React.ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(<QueryClientProvider client={client}>{element}</QueryClientProvider>);
}

/** A phone: a browser that can hand files to other apps. */
function withShareSheet(share: (data: ShareData) => Promise<void>) {
  Object.defineProperty(navigator, 'share', { configurable: true, value: share });
  Object.defineProperty(navigator, 'canShare', { configurable: true, value: () => true });
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.get.mockImplementation((url: string) =>
    Promise.resolve({ data: url.endsWith('card.png') ? CARD : null }),
  );
});

afterEach(() => {
  Reflect.deleteProperty(navigator, 'share');
  Reflect.deleteProperty(navigator, 'canShare');
});

describe('ShareImageButton', () => {
  it('hands the picture to the share sheet where there is one', async () => {
    const share = vi.fn().mockResolvedValue(undefined);
    withShareSheet(share);
    show(<ShareImageButton year={2026} />);
    await userEvent.click(screen.getByRole('button', { name: 'Share picture' }));

    await waitFor(() => expect(share).toHaveBeenCalledOnce());
    const [file] = share.mock.calls[0][0].files;
    expect(file.name).toBe('vazute-2026.png');
    expect(file.type).toBe('image/png');
    expect(mocks.saveFile).not.toHaveBeenCalled();
  });

  it('asks for a second tap when the picture outlasted the first, without fetching again', async () => {
    const share = vi
      .fn()
      .mockRejectedValueOnce(new DOMException('expired', 'NotAllowedError'))
      .mockResolvedValue(undefined);
    withShareSheet(share);
    show(<ShareImageButton year={2026} />);
    await userEvent.click(screen.getByRole('button', { name: 'Share picture' }));
    expect(await screen.findByText('The picture is ready. Tap once more.')).toBeInTheDocument();

    await userEvent.click(screen.getByRole('button', { name: 'Share picture' }));
    await waitFor(() => expect(share).toHaveBeenCalledTimes(2));
    expect(mocks.get).toHaveBeenCalledOnce();
  });

  it('says nothing when the member closes the sheet', async () => {
    withShareSheet(vi.fn().mockRejectedValue(new DOMException('closed', 'AbortError')));
    show(<ShareImageButton year={2026} />);
    await userEvent.click(screen.getByRole('button', { name: 'Share picture' }));
    await waitFor(() => expect(screen.getByRole('button')).toBeEnabled());
    expect(screen.getByRole('status')).toBeEmptyDOMElement();
  });

  it('downloads it everywhere else', async () => {
    show(<ShareImageButton year={2026} />);
    await userEvent.click(screen.getByRole('button', { name: 'Download picture' }));
    await waitFor(() => expect(mocks.saveFile).toHaveBeenCalledWith(CARD, 'vazute-2026.png'));
  });

  it('admits when the picture could not be made', async () => {
    mocks.get.mockRejectedValue(new Error('down'));
    show(<ShareImageButton year={2026} />);
    await userEvent.click(screen.getByRole('button', { name: 'Download picture' }));
    expect(await screen.findByText(/could not be made/)).toBeInTheDocument();
  });
});

describe('RecapSharePanel', () => {
  it('has no link until it is switched on, and then shows no name', async () => {
    mocks.put.mockResolvedValue({ data: LINK });
    show(<RecapSharePanel year={2026} />);
    const toggle = await screen.findByRole('switch', { name: 'Public link' });
    await waitFor(() => expect(toggle).toBeEnabled());
    expect(toggle).not.toBeChecked();
    expect(screen.queryByLabelText('Recap address')).not.toBeInTheDocument();

    await userEvent.click(toggle);
    expect(await screen.findByLabelText('Recap address')).toHaveValue(
      `${window.location.origin}/recap/${LINK.id}`,
    );
    expect(mocks.put.mock.calls[0][1]).toMatchObject({ year: 2026, show_username: false });
    expect(screen.getByRole('switch', { name: 'Show my username' })).not.toBeChecked();
  });

  it('shows the name when asked to, and takes the link away when switched off', async () => {
    mocks.get.mockResolvedValue({ data: LINK });
    mocks.put.mockResolvedValue({ data: { ...LINK, show_username: true } });
    mocks.delete.mockResolvedValue({});
    show(<RecapSharePanel year={2026} />);
    await userEvent.click(await screen.findByRole('switch', { name: 'Show my username' }));
    await waitFor(() =>
      expect(screen.getByRole('switch', { name: 'Show my username' })).toBeChecked(),
    );

    await userEvent.click(screen.getByRole('switch', { name: 'Public link' }));
    await waitFor(() =>
      expect(screen.queryByLabelText('Recap address')).not.toBeInTheDocument(),
    );
    expect(mocks.delete).toHaveBeenCalledOnce();
  });

  it('leaves the switch where it was when the change fails', async () => {
    mocks.put.mockRejectedValue(new Error('down'));
    show(<RecapSharePanel year={2026} />);
    const toggle = await screen.findByRole('switch', { name: 'Public link' });
    await waitFor(() => expect(toggle).toBeEnabled());
    await userEvent.click(toggle);
    expect(await screen.findByRole('alert')).toHaveTextContent('could not be changed');
    expect(toggle).not.toBeChecked();
  });
});
