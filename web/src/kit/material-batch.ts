export type MaterialResult<T> =
  PromiseSettledResult<T> | { status: "cancelled" };

// Only start more work after a worker has acknowledged the last item (including
// its checkpoint). Aborting never mislabels an in-flight write as cancelled.
export async function runMaterialBatch<T, R>({
  items,
  processItem,
  signal,
  concurrency = 2,
  onProgress,
}: {
  items: readonly T[];
  processItem: (item: T, index: number, signal?: AbortSignal) => Promise<R>;
  signal?: AbortSignal;
  concurrency?: number;
  onProgress?: (progress: {
    completed: number;
    total: number;
    failed: number;
  }) => void;
}): Promise<MaterialResult<R>[]> {
  if (!Number.isInteger(concurrency) || concurrency < 1 || concurrency > 8)
    throw new RangeError("并发数须为 1 至 8 的整数");
  const queue = items.slice();
  const total = queue.length;
  const result = queue.map((): MaterialResult<R> => ({ status: "cancelled" }));
  let next = 0,
    completed = 0,
    failed = 0;
  async function worker() {
    while (!signal?.aborted && next < total) {
      const i = next++;
      try {
        result[i] = {
          status: "fulfilled",
          value: await processItem(queue[i], i, signal),
        };
      } catch (reason) {
        result[i] = { status: "rejected", reason };
        failed++;
      }
      onProgress?.({ completed: ++completed, total, failed });
    }
  }
  await Promise.all(
    Array.from({ length: Math.min(total, concurrency) }, worker),
  );
  return result;
}
