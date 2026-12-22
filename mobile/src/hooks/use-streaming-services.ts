import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { apiRequest } from '@/lib/api';
import type { StreamingServicesResponse } from '@/types';

const key = ['streaming-services'] as const;

export function useStreamingServices(enabled = true) {
  return useQuery({
    queryKey: key,
    queryFn: () => apiRequest<StreamingServicesResponse>('/media/streaming-services'),
    staleTime: 60 * 60 * 1000,
    enabled,
  });
}

export function useToggleStreamingService() {
  const queryClient = useQueryClient();
  const show = (providerId: number, selected: boolean) =>
    queryClient.setQueryData<StreamingServicesResponse>(key, (data) =>
      data && {
        ...data,
        services: data.services.map((service) =>
          service.provider_id === providerId ? { ...service, selected } : service,
        ),
      },
    );
  return useMutation({
    mutationFn: ({ providerId, selected }: { providerId: number; selected: boolean }) =>
      apiRequest(`/media/streaming-services/${providerId}`, {
        method: selected ? 'PUT' : 'DELETE',
      }),
    // One service at a time, so ticking five in a row never undoes the others.
    onMutate: ({ providerId, selected }) => {
      show(providerId, selected);
    },
    onError: (_error, { providerId, selected }) => {
      show(providerId, !selected);
    },
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ['discovery', 'tonight'] }),
  });
}
