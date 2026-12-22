import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import api from '@/lib/api';
import type { StreamingServicesResponse } from '@/types';

const key = ['streaming-services'] as const;

export function useStreamingServices() {
  return useQuery<StreamingServicesResponse>({
    queryKey: key,
    queryFn: async () => (await api.get('/media/streaming-services')).data,
    staleTime: 60 * 60 * 1000,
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
    mutationFn: async ({ providerId, selected }: { providerId: number; selected: boolean }) => {
      const url = `/media/streaming-services/${providerId}`;
      await (selected ? api.put(url) : api.delete(url));
    },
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
