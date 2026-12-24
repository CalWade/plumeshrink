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
export type MediaKind = "image" | "video" | "other";
export type VideoDiagnostics = {
  profile: string;
  stage: "probe" | "fileAccess" | "publication" | "admission" | "sampling" | "encoding" | "metadata" | "verification" | "sizeGuard" | "complete";
  track?: string | null;
  detail?: string | null;
  candidateBytes?: number | null;
  sampleGainPercent?: number | null;
  sampleError?: string | null;
  durationAdjustment?: { containerSeconds: number | null; videoPacketSeconds: number; effectiveSeconds: number } | null;
  audioCopyRetries: number[];
};
export type Row = {
  index: number;
  file: string;
  result?: string | null;
  status: Status;
  reason: string;
  before: number;
  after: number;
  mediaKind: MediaKind;
  processing?: { startedMs: number; durationMs: number };
  diagnostics?: VideoDiagnostics;
};
export type CurrentFile = { path: string } & (
  | { phase: "preparing" | "checking"; fraction?: never }
  | { phase: "sampling"; sample: number; fraction?: never }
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
