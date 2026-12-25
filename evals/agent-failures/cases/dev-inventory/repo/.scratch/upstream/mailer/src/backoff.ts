export function wait(attempt: number): number {
  const retry_after = attempt * 15;
  return retry_after;
}
