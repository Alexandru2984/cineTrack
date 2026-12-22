import { fireEvent, render, screen } from '@testing-library/react-native';

import { StreamingServicesSection } from '@/components/streaming-services-section';
import { useStreamingServices, useToggleStreamingService } from '@/hooks/use-streaming-services';

jest.mock('@/hooks/use-t', () => ({ useT: () => (key: string) => key }));
jest.mock('@/hooks/use-streaming-services', () => ({
  useStreamingServices: jest.fn(),
  useToggleStreamingService: jest.fn(),
}));
jest.mock('@/lib/http', () => ({ getErrorMessage: (_: unknown, fallback: string) => fallback }));
jest.mock('@/components/poster', () => ({ imageUrl: (path: string | null) => path }));
jest.mock('expo-image', () => {
  const { View } = jest.requireActual('react-native');
  return { Image: View };
});
// The icon package ships ES modules only; an icon is nothing these tests read.
jest.mock('lucide-react-native', () => ({ Check: () => null, MonitorPlay: () => null }));

// The first render goes through Babel, which can pass Jest's 5 s default on a
// cold cache.
jest.setTimeout(30_000);

const mutate = jest.fn();
const service = (provider_id: number, name: string, well_known: boolean, selected: boolean) => ({
  provider_id,
  name,
  logo_path: null,
  well_known,
  selected,
});

beforeEach(() => {
  jest.clearAllMocks();
  jest.mocked(useStreamingServices).mockReturnValue({
    data: {
      region: 'RO',
      services: [
        service(8, 'Netflix', true, false),
        service(1899, 'HBO Max', true, true),
        service(190, 'Curiosity Stream', false, false),
        service(551, 'Magellan TV', false, true),
      ],
    },
    isError: false,
  } as unknown as ReturnType<typeof useStreamingServices>);
  jest.mocked(useToggleStreamingService).mockReturnValue({
    mutate,
    isError: false,
    isSuccess: false,
  } as unknown as ReturnType<typeof useToggleStreamingService>);
});

it('shows the well known and the picked, and the rest on request', async () => {
  await render(<StreamingServicesSection />);
  const names = () =>
    screen.getAllByRole('checkbox').map((service) => service.props.accessibilityLabel);
  expect(names()).toEqual(['Netflix', 'HBO Max', 'Magellan TV']);

  await fireEvent.press(screen.getByRole('button', { name: 'services.showAll' }));
  expect(names()).toEqual(['Netflix', 'HBO Max', 'Curiosity Stream', 'Magellan TV']);
});

it('ticks and unticks one service at a time', async () => {
  await render(<StreamingServicesSection />);
  await fireEvent.press(screen.getByRole('checkbox', { name: 'Netflix' }));
  expect(mutate).toHaveBeenLastCalledWith({ providerId: 8, selected: true });
  await fireEvent.press(screen.getByRole('checkbox', { name: 'HBO Max' }));
  expect(mutate).toHaveBeenLastCalledWith({ providerId: 1899, selected: false });
});
