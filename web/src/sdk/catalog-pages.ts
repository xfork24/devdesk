type CatalogPage<T> = {
  records: T[];
  total: number;
  version?: string | number;
};

// A publication can land between two pages. Restart that read automatically.
export async function readCatalogPages<T>(
  read: (offset: number, version?: string | number) => Promise<CatalogPage<T>>,
  signal?: AbortSignal,
): Promise<T[]> {
  for (let attempt = 0; ; attempt++) {
    const records: T[] = [];
    let version: string | number | undefined;
    try {
      for (;;) {
        signal?.throwIfAborted();
        const page = await read(records.length, version);
        if (version !== undefined && page.version !== version)
          throw Object.assign(new Error("配置目录正在更新"), {
            code: "catalog_changed",
          });
        version = page.version;
        records.push(...page.records);
        if (records.length >= page.total || !page.records.length)
          return records;
      }
    } catch (error) {
      const changed =
        error instanceof Error &&
        "code" in error &&
        error.code === "catalog_changed";
      if (signal?.aborted || !changed || attempt >= 3) throw error;
    }
  }
}
