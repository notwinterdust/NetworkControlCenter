const UNITS = ["B", "KB", "MB", "GB"] as const;

function scale(n: number): { value: number; unit: number } {
  let value = n;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit += 1;
  }
  return { value, unit };
}

export function formatBytes(n: number): string {
  const { value, unit } = scale(n);
  return `${unit === 0 ? Math.round(value).toString() : value.toFixed(1)} ${UNITS[unit]}`;
}

export function formatRate(bytesPerSec: number): string {
  return `${formatBytes(bytesPerSec)}/s`;
}

export function formatDeadline(deadlineMs: number, nowMs: number): string {
  const seconds = Math.max(0, Math.ceil((deadlineMs - nowMs) / 1000));
  return `${seconds} s`;
}
