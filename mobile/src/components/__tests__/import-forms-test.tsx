import { act, fireEvent, render, screen } from '@testing-library/react-native';

import { FileImportForm } from '@/components/import-forms';
import { pickImportFiles } from '@/lib/import';

const mockMutate = jest.fn();
jest.mock('@/hooks/use-t', () => ({
  useT: () => (key: string, params?: Record<string, unknown>) =>
    params ? `${key}:${JSON.stringify(params)}` : key,
}));
jest.mock('@/hooks/use-import', () => ({
  useStartFileImport: () => ({ mutate: mockMutate, reset: jest.fn(), isPending: false, error: null }),
  useStartImport: jest.fn(),
}));
jest.mock('@/lib/import', () => ({ pickImportFiles: jest.fn(), pickTVTimeImportFile: jest.fn() }));
jest.mock('@/lib/http', () => ({ getErrorMessage: (error: Error) => error.message }));
jest.mock('lucide-react-native', () => ({
  FileJson: () => null,
  FileSpreadsheet: () => null,
  UploadCloud: () => null,
  X: () => null,
}));

jest.setTimeout(30_000);

const press = async (name: string) => {
  await act(async () => {
    fireEvent.press(screen.getByRole('button', { name }));
  });
};

describe('FileImportForm', () => {
  it('sends what was picked, once something was', async () => {
    const onStarted = jest.fn();
    await render(<FileImportForm source="imdb" onStarted={onStarted} />);
    expect(screen.getByRole('button', { name: 'imports.start' })).toBeDisabled();

    jest.mocked(pickImportFiles).mockRejectedValueOnce(new Error('too large'));
    await press('imports.chooseFiles');
    expect(screen.getByText('too large')).toBeTruthy();

    const files = ['ratings.csv', 'watchlist.csv'].map((name) => ({
      uri: `file:///${name}`,
      name,
      mimeType: 'text/csv',
      size: 1,
    }));
    jest.mocked(pickImportFiles).mockResolvedValueOnce(files);
    await press('imports.chooseFiles');
    expect(screen.queryByText('too large')).toBeNull();
    expect(screen.getByText(/ratings.csv, watchlist.csv/)).toBeTruthy();

    await press('imports.start');
    expect(mockMutate).toHaveBeenCalledWith(files, expect.anything());
    mockMutate.mock.calls[0][1].onSuccess({ job_id: 'job-1' });
    expect(onStarted).toHaveBeenCalledWith('job-1');
  });
});
