import { invoke } from "@tauri-apps/api/core";

export type DiskEntry = {
  id: number;
  name: string;
  size: number;
  directory: boolean;
};
export type Listing = {
  id: number;
  path: string;
  size: number;
  count: number;
  entries: DiskEntry[];
};
export type Phase = "scanning" | "partial" | "watching" | "complete" | "error";
export type Snapshot = {
  phase: Phase;
  current: string;
  files: number;
  bytes: number;
  skipped: number;
  warning: string;
  revision: number;
  view: Listing | null;
};
export type Volume = { total: number; used: number; available: number };
export type DeleteTarget = { path: string; identity: string; directory: boolean };
export const disk = {
  pick: () => invoke<string | null>("pick_directory"),
  volume: (path: string) => invoke<Volume>("disk_volume", { path }),
  start: (job: string, path: string) =>
    invoke<void>("disk_scan", { job, path }),
  control: (
    job: string,
    options: { paused?: boolean; stop?: boolean; hidden?: boolean },
  ) => invoke<void>("disk_control", { job, ...options }),
  clear: (job: string) => invoke<void>("disk_clear", { job }),
  list: (job: string, id: number, limit: number, revision: number | null) =>
    invoke<Snapshot>("disk_list", { job, id, limit, revision }),
  path: (job: string, id: number) =>
    invoke<string>("disk_entry_path", { job, id }),
  deleteTarget: (job: string, id: number) => invoke<DeleteTarget>("disk_delete_target", { job, id }),
  deleteEntry: (job: string, id: number, target: DeleteTarget) => invoke<void>("disk_delete", { job, id, target }),
  reveal: (job: string, id: number) => invoke<void>("disk_reveal", { job, id }),
};
