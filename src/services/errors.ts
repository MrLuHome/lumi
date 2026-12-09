export function toUserError(error: unknown, fallback = "操作失败，请重试"): string {
  if (error instanceof Error) return error.message;
  if (typeof error === "string") return error;
  if (
    error &&
    typeof error === "object" &&
    typeof (error as { message?: unknown }).message === "string"
  ) {
    return (error as { message: string }).message;
  }
  return fallback;
}

export function isUserCancelled(message: string): boolean {
  return message.includes("取消") || message.toLowerCase().includes("cancel");
}
