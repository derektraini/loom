export function wait(attempt: number): number {
  const retry_after = attempt * 30;
  return retry_after;
}
