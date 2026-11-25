import type { ApiError } from "../bindings/ApiError";

export function toApiError(e: unknown): ApiError {
  if (typeof e === "object" && e !== null) {
    const candidate = e as { code?: unknown; message?: unknown; details?: unknown };
    if (typeof candidate.code === "string" && typeof candidate.message === "string") {
      return {
        code: candidate.code as ApiError["code"],
        message: candidate.message,
        details: typeof candidate.details === "string" ? candidate.details : null,
      };
    }
  }
  return { code: "internal", message: String(e), details: null };
}

export function describe(e: ApiError): string {
  return `${e.code}: ${e.message}`;
}
