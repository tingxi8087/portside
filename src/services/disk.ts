import { Channel, invoke } from '@tauri-apps/api/core';

export type DiskProgress = { files: number; bytes: number; skipped: number };
export type DiskEntry = { id: number; name: string; size: number; directory: boolean };
export type Listing = { path: string; size: number; count: number; entries: DiskEntry[] };

export const disk = {
  pick: () => invoke<string | null>('pick_directory'),
  scan(job: string, path: string, update: (value: DiskProgress) => void) {
    const progress = new Channel<DiskProgress>();
    progress.onmessage = update;
    return invoke<DiskProgress>('disk_scan', {job, path, progress});
  },
  stop: (job: string) => invoke<void>('disk_stop', {job}),
  list: (job: string, id: number, offset = 0) => invoke<Listing>('disk_list', {job, id, offset}),
  reveal: (job: string, id: number) => invoke<void>('disk_reveal', {job, id}),
};
