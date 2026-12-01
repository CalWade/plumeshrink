export type Mode = "everyday" | "archive";
export type Output = "mirror" | "inPlace";
export type Speed = "compact" | "fast";
export type Options = { mode: Mode; output: Output; speed: Speed };
export type Preview = {
  id: string;
  root: string;
  images: number;
  videos: number;
  files: number;
  bytes: number;
  free: number;
  recommended: number;
};
export type Status = "compressed" | "kept" | "skipped";
export type Row = {
  index: number;
  file: string;
  result?: string;
  status: Status;
  reason: string;
  before: number;
  after: number;
};
export type CurrentFile = { path: string } & (
  | { phase: "preparing" | "checking"; fraction?: never }
  | { phase: "encoding"; fraction: number | null }
);
export type Snapshot = {
  phase: string;
  message?: string;
  root?: string;
  output?: string;
  options?: Options;
  total: number;
  completed: number;
  compressed: number;
  kept: number;
  skipped: number;
  bytes: number;
  processed: number;
  saved: number;
  fraction: number;
  current: CurrentFile[];
  elapsedMs: number;
  free?: number;
};
export const finished = (phase: string) =>
  phase === "finished" || phase === "cancelled";
